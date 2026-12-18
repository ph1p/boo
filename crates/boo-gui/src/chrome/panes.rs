//! How panes share the window: where each pane goes, the borders between them
//! and how dragging a border resizes them. [`SplitLayout`] is the standard
//! split tree; another [`PaneLayout`] (tabs as columns, a floating quick
//! terminal) drops in through [`super::Chrome::layout`].

use boo_core::workspace::FloatRect;
use boo_core::{Id, SplitDirection, SplitTree};
use boo_plugin::style::{Motion, Space, Type};
use eframe::egui::{self, CursorIcon, Painter, Pos2};

use super::dock::Hole;
use super::Tokens;
use crate::layout::{dividers, pane_rects, with_ratio, Divider};

/// Where a pane was drawn last frame, for mouse hit tests and overlays.
#[derive(Clone, Copy, Debug)]
pub struct PaneArea {
    pub pane: Id,
    /// The tab bar (empty when the pane has none).
    pub bar: egui::Rect,
    /// Below the tab bar: clicks here focus the pane.
    pub body: egui::Rect,
    /// The terminal grid inside the padding.
    pub inner: egui::Rect,
    /// The bottom of the body that parts docked under the terminal take
    /// ([`super::Part::pane_footer`]); empty when none does.
    pub footer: egui::Rect,
}

/// Places panes and their borders.
pub trait PaneLayout {
    /// Each pane's rect in `outer`, and the borders a drag can move.
    fn layout(&self, tree: &SplitTree, outer: boo_core::Rect) -> (Vec<(Id, boo_core::Rect)>, Vec<Divider>);
    /// The border under `pos`, if any.
    fn divider_at<'a>(&self, dividers: &'a [Divider], pos: Pos2) -> Option<&'a Divider>;
    /// The tree after `divider` is dragged to `pos`.
    fn resize(&self, tree: &SplitTree, divider: &Divider, pos: Pos2) -> SplitTree;
    /// Space between a pane's edge and its terminal grid.
    fn padding(&self) -> f32;
    /// Marks the focused pane's body; `panes` is how many show. The island
    /// card's `focus_border` already marks it, so the default draws nothing.
    fn paint_focus(&self, _painter: &Painter, _body: egui::Rect, _panes: usize, _tokens: &Tokens) {}
    /// Leaves `hole` free for a sidebar docked between pane columns (see
    /// [`super::dock`]); a layout without columns ignores it.
    fn set_hole(&mut self, _hole: Option<Hole>) {}
}

/// The split tree as Boo draws it: each pane its own island, the backdrop
/// showing in the gap between them; the gap is the divider to drag.
#[derive(Clone, Copy, Debug)]
pub struct SplitLayout {
    pub gap: f64,
    /// Width of the strip around a split border that grabs it.
    pub grab: f64,
    /// Smallest pane a divider drag leaves, in points.
    pub min_pane: f64,
    pub padding: f32,
    /// Room for a sidebar docked between columns.
    pub hole: Option<Hole>,
}

impl Default for SplitLayout {
    fn default() -> Self {
        let gap = boo_app::themes::chrome::metrics::GAP as f64;
        SplitLayout { gap, grab: gap + 4.0, min_pane: 80.0, padding: Space::XS, hole: None }
    }
}

impl PaneLayout for SplitLayout {
    fn layout(&self, tree: &SplitTree, outer: boo_core::Rect) -> (Vec<(Id, boo_core::Rect)>, Vec<Divider>) {
        let Some(hole) = self.hole else { return (pane_rects(tree, outer, self.gap), dividers(tree, outer)) };
        // Laid out without the hole, then moved apart around it.
        let narrow = boo_core::Rect::new(outer.x, outer.y, outer.width - hole.shift, outer.height);
        let rects = pane_rects(tree, narrow, self.gap).into_iter().map(|(id, r)| (id, hole.rect(r))).collect();
        // The border the hole sits on is the sidebar's left edge: the
        // sidebar resizes from it, so it is no pane divider to drag.
        let dividers = dividers(tree, narrow).iter().filter(|d| !hole.on_edge(d)).map(|d| hole.divider(d)).collect();
        (rects, dividers)
    }

    fn divider_at<'a>(&self, dividers: &'a [Divider], pos: Pos2) -> Option<&'a Divider> {
        let (x, y) = (pos.x as f64, pos.y as f64);
        dividers.iter().rev().find(|d| {
            let r = d.hit_rect(self.grab);
            x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
        })
    }

    fn resize(&self, tree: &SplitTree, divider: &Divider, pos: Pos2) -> SplitTree {
        let ratio = match self.hole {
            Some(hole) => {
                hole.undo_divider(divider).ratio_at(hole.drag_x(divider, pos.x as f64), pos.y as f64, self.min_pane)
            }
            None => divider.ratio_at(pos.x as f64, pos.y as f64, self.min_pane),
        };
        with_ratio(tree, &divider.path, ratio)
    }

    fn padding(&self) -> f32 {
        self.padding
    }

    fn set_hole(&mut self, hole: Option<Hole>) {
        self.hole = hole;
    }
}

/// Converts a layout rect to egui's.
pub fn to_egui(rect: boo_core::Rect) -> egui::Rect {
    egui::Rect::from_min_size(
        egui::pos2(rect.x as f32, rect.y as f32),
        egui::vec2(rect.width as f32, rect.height as f32),
    )
}

/// Converts an egui rect to the layout's.
pub fn to_core(rect: egui::Rect) -> boo_core::Rect {
    boo_core::Rect::new(rect.left() as f64, rect.top() as f64, rect.width() as f64, rect.height() as f64)
}

/// The resize grip on a hovered or dragged divider: a rounded bar centred
/// in the gap, 6pt in
/// from both ends: [`boo_plugin::ui::resize_grip`], as every resizable edge.
pub fn paint_divider_grip(ctx: &egui::Context, divider: &Divider, dragging: bool, color: egui::Color32) {
    let span = to_egui(divider.span);
    let at = divider.position as f32;
    let (edge, vertical) = match divider.direction {
        SplitDirection::Horizontal => {
            (egui::Rect::from_min_max(egui::pos2(at, span.top()), egui::pos2(at, span.bottom())), true)
        }
        SplitDirection::Vertical => {
            (egui::Rect::from_min_max(egui::pos2(span.left(), at), egui::pos2(span.right(), at)), false)
        }
    };
    let layer = egui::LayerId::new(egui::Order::Middle, egui::Id::unique("boo.divider-grip"));
    let shown = grip_fade_in(ctx);
    boo_plugin::ui::resize_grip(&ctx.layer_painter(layer), edge, vertical, dragging, color.gamma_multiply(shown));
}

/// How far the divider grip has faded in, 0 to 1, over [`Motion::HOVER`].
/// It is painted only while a divider is hovered or dragged, so a frame
/// without it starts the fade over. Per window: each has its own dividers.
fn grip_fade_in(ctx: &egui::Context) -> f32 {
    let id = egui::Id::unique("boo.divider-grip.fade").with(ctx.viewport_id());
    let frame = ctx.cumulative_frame_nr();
    let now = ctx.input(|i| i.time);
    let start = ctx.data_mut(|data| {
        let (last, start) = data.get_temp::<(u64, f64)>(id).unwrap_or((0, now));
        let start = if last + 1 >= frame && last != 0 { start } else { now };
        data.insert_temp(id, (frame, start));
        start
    });
    let secs = Motion::secs(ctx, Motion::HOVER);
    if secs <= 0.0 {
        return 1.0;
    }
    let t = ((now - start) / f64::from(secs)) as f32;
    if t < 1.0 {
        ctx.request_repaint();
    }
    Motion::ease_out(t)
}

/// Resize arrows for a split border running in `direction`.
pub fn divider_cursor(ctx: &egui::Context, direction: Option<SplitDirection>) {
    match direction {
        Some(SplitDirection::Horizontal) => ctx.set_cursor_icon(CursorIcon::ResizeHorizontal),
        Some(SplitDirection::Vertical) => ctx.set_cursor_icon(CursorIcon::ResizeVertical),
        None => {}
    }
}

/// Height of the grip strip across the top of a floating pane.
pub const STRIP_HEIGHT: f32 = Space::LG;
/// Height of the strip of minimised panes below the layout.
pub const TRAY_HEIGHT: f32 = Space::XXL + Space::XS;
/// Widest a chip in that strip grows.
const CHIP_MAX: f32 = 180.0;
/// Width of the Dock button in the grip strip.
const DOCK_WIDTH: f32 = 36.0;

/// What a floating pane's grip, handle or dock button asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FloatEdit {
    /// Pressed: focus the pane and bring it to the top.
    Raise(Id),
    /// Dragged by the grip, by this many points.
    Move(Id, egui::Vec2),
    /// Dragged by the corner handle, by this many points.
    Resize(Id, egui::Vec2),
    Dock(Id),
}

/// The least a panel card shrinks to while its neighbour grows.
pub const PANEL_CARD_MIN: f32 = 72.0;

/// The cards' weights: an unset one takes the mean of the set ones, so a
/// new card gets an even share; with none set, all are equal.
pub fn card_weights(weights: &[Option<f64>]) -> Vec<f32> {
    let set: Vec<f64> = weights.iter().flatten().copied().filter(|w| w.is_finite() && *w > 0.0).collect();
    let mean = if set.is_empty() { 1.0 } else { set.iter().sum::<f64>() / set.len() as f64 };
    weights.iter().map(|w| w.filter(|w| w.is_finite() && *w > 0.0).unwrap_or(mean) as f32).collect()
}

/// A panel pane's cards, top to bottom: `gap` apart, each as tall as its
/// share of `weights`, and at least [`PANEL_CARD_MIN`] while that fits.
pub fn panel_cards(rect: egui::Rect, weights: &[f32], gap: f32) -> Vec<egui::Rect> {
    let count = weights.len();
    let available = rect.height() - gap * count.saturating_sub(1) as f32;
    let heights = boo_plugin::ui::heights(available, weights, &vec![PANEL_CARD_MIN; count]);
    let mut top = rect.top();
    heights
        .into_iter()
        .map(|height| {
            let card = egui::Rect::from_x_y_ranges(rect.x_range(), top..=top + height);
            top += height + gap;
            card
        })
        .collect()
}

/// `heights` with the divider below card `index` moved by `dy`: only the
/// two cards beside it change, and each keeps at least [`PANEL_CARD_MIN`]
/// (or half the pair, when the pair is smaller than twice that).
pub fn traded(heights: &[f32], index: usize, dy: f32) -> Vec<f32> {
    let mut out = heights.to_vec();
    let (Some(&above), Some(&below)) = (heights.get(index), heights.get(index + 1)) else { return out };
    let pair = above + below;
    let min = PANEL_CARD_MIN.min(pair / 2.0);
    let moved = (above + dy).clamp(min, pair - min);
    out[index] = moved;
    out[index + 1] = pair - moved;
    out
}

/// What a panel pane's card dividers did this frame.
#[derive(Clone, Debug, PartialEq)]
pub enum CardResize {
    Idle,
    /// A divider is held: the cards' heights as it stands.
    Dragging(Vec<f32>),
    /// A divider was let go at these heights.
    Done(Vec<f32>),
    /// A divider was double-clicked: back to even shares.
    Reset,
}

/// The handles in the gaps between a panel pane's cards: drag one to trade
/// height between the two cards beside it, double-click it for even shares.
pub fn card_dividers(ui: &egui::Ui, pane: Id, cards: &[egui::Rect], accent: egui::Color32) -> CardResize {
    let key = egui::Id::unique(("boo.panel_card_resize", pane));
    let mut out = CardResize::Idle;
    for (index, pair) in cards.windows(2).enumerate() {
        let band = egui::Rect::from_x_y_ranges(pair[0].x_range(), pair[0].bottom() - 2.0..=pair[1].top() + 2.0);
        let response = ui
            .interact(band, key.with(index), egui::Sense::click_and_drag())
            .on_hover_cursor(CursorIcon::ResizeVertical);
        if response.double_clicked() {
            out = CardResize::Reset;
        }
        if response.drag_started() {
            // Measured from the press, so the divider follows the pointer
            // and comes back with it after a stop at a card's minimum.
            let heights: Vec<f32> = cards.iter().map(egui::Rect::height).collect();
            let press = response.interact_pointer_pos().map_or(band.center().y, |pos| pos.y);
            ui.data_mut(|data| data.insert_temp(key, (heights, press)));
        }
        if response.dragged() || response.drag_stopped() {
            let start: Option<(Vec<f32>, f32)> = ui.data(|data| data.get_temp(key));
            if let (Some((heights, press)), Some(pointer)) = (start, ui.ctx().pointer_latest_pos()) {
                let heights = traded(&heights, index, pointer.y - press);
                out = if response.drag_stopped() { CardResize::Done(heights) } else { CardResize::Dragging(heights) };
            }
            if response.drag_stopped() {
                ui.data_mut(|data| data.remove::<(Vec<f32>, f32)>(key));
            }
        }
        if response.hovered() || response.dragged() {
            ui.painter().hline(band.x_range().shrink(Space::LG), band.center().y, egui::Stroke::new(2.0, accent));
        }
    }
    out
}

/// Where a floating pane lies in the pane area `outer`.
pub fn float_frame(outer: egui::Rect, rect: FloatRect) -> egui::Rect {
    let rect = rect.clamped();
    egui::Rect::from_min_size(
        egui::pos2(outer.left() + rect.x as f32 * outer.width(), outer.top() + rect.y as f32 * outer.height()),
        egui::vec2(rect.width as f32 * outer.width(), rect.height as f32 * outer.height()),
    )
}

/// `rect` moved (or, with `resize`, grown) by `delta` points in `outer`.
pub fn float_dragged(outer: egui::Rect, rect: FloatRect, delta: egui::Vec2, resize: bool) -> FloatRect {
    let (dx, dy) = (delta.x as f64 / outer.width().max(1.0) as f64, delta.y as f64 / outer.height().max(1.0) as f64);
    if resize {
        FloatRect { width: rect.width + dx, height: rect.height + dy, ..rect }
    } else {
        FloatRect { x: rect.x + dx, y: rect.y + dy, ..rect }
    }
    .clamped()
}

/// The corner a floating pane is resized by, inside its `body`.
pub fn resize_handle(body: egui::Rect) -> egui::Rect {
    egui::Rect::from_min_size(body.right_bottom() - egui::vec2(Space::XL, Space::XL), egui::vec2(Space::XL, Space::XL))
}

/// Paints a soft shadow under a floating pane.
pub fn paint_float_shadow(ctx: &egui::Context, painter: &Painter, frame: egui::Rect, radius: f32) {
    let color = ctx.global_style().visuals.popup_shadow.color;
    let shadow = egui::epaint::Shadow { offset: [0, 6], blur: 24, spread: 0, color };
    painter.add(shadow.as_shape(frame, radius));
}

/// The strip across the top of a floating pane: a grip to drag it by and a
/// Dock button. Also swallows the pointer over the whole `frame`, so widgets of
/// the layout beneath do not react through the pane. Call it before the pane's
/// own widgets.
pub fn float_strip(ui: &mut egui::Ui, pane: Id, frame: egui::Rect, focused: bool, tokens: &Tokens) -> Vec<FloatEdit> {
    let mut edits = Vec::new();
    let strip = egui::Rect::from_min_size(frame.min, egui::vec2(frame.width(), STRIP_HEIGHT));
    let dock = egui::Rect::from_min_size(
        egui::pos2(strip.right() - DOCK_WIDTH, strip.top()),
        egui::vec2(DOCK_WIDTH, STRIP_HEIGHT),
    );
    let key = pane.to_string();
    ui.interact(frame, egui::Id::unique(("float-block", &key)), egui::Sense::click_and_drag());
    let grip = ui.interact(strip, egui::Id::unique(("float-grip", &key)), egui::Sense::click_and_drag());
    let button = ui.interact(dock, egui::Id::unique(("float-dock", &key)), egui::Sense::click());

    let painter = ui.painter();
    let color = if focused { tokens.accent } else { tokens.text_faint };
    let pill = egui::Rect::from_center_size(strip.center(), egui::vec2(Space::XXL + Space::LG, Space::XXS));
    painter.rect_filled(pill, Space::XXS / 2.0, color);
    let label = if button.hovered() { tokens.text } else { tokens.text_muted };
    painter.text(dock.center(), egui::Align2::CENTER_CENTER, "Dock", Type::Caption.font(), label);

    if grip.hovered() || grip.dragged() {
        ui.ctx().set_cursor_icon(if grip.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab });
    }
    if grip.drag_started() || grip.clicked() {
        edits.push(FloatEdit::Raise(pane));
    }
    if grip.dragged() && grip.drag_delta() != egui::Vec2::ZERO {
        edits.push(FloatEdit::Move(pane, grip.drag_delta()));
    }
    if grip.double_clicked() || button.clicked() {
        edits.push(FloatEdit::Dock(pane));
    }
    edits
}

/// The corner handle of a floating pane. Call it after the pane's content so
/// it sits on top of it.
pub fn float_handle(ui: &mut egui::Ui, pane: Id, body: egui::Rect, tokens: &Tokens) -> Vec<FloatEdit> {
    let handle = resize_handle(body);
    let response =
        ui.interact(handle, egui::Id::unique(("float-handle", pane.to_string())), egui::Sense::click_and_drag());
    let color = if response.hovered() || response.dragged() { tokens.text_muted } else { tokens.text_faint };
    let stroke = egui::Stroke::new(1.0, color);
    let corner = handle.right_bottom() - egui::vec2(Space::XS, Space::XS);
    for step in [Space::SM, Space::MD, Space::LG] {
        ui.painter().line_segment([corner - egui::vec2(step, 0.0), corner - egui::vec2(0.0, step)], stroke);
    }
    let mut edits = Vec::new();
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeNwSe);
    }
    if response.drag_started() {
        edits.push(FloatEdit::Raise(pane));
    }
    if response.dragged() && response.drag_delta() != egui::Vec2::ZERO {
        edits.push(FloatEdit::Resize(pane, response.drag_delta()));
    }
    edits
}

/// The strip of minimised panes in `rect`: one chip per pane. Returns the pane
/// whose chip was clicked.
pub fn minimised_tray(ui: &mut egui::Ui, rect: egui::Rect, chips: &[(Id, String)], tokens: &Tokens) -> Option<Id> {
    let font = Type::Caption.font();
    let mut clicked = None;
    let mut x = rect.left() + Space::XS;
    let height = rect.height() - Space::SM;
    for (pane, title) in chips {
        let galley = ui.painter().layout_no_wrap(title.clone(), font.clone(), tokens.tab_inactive_text);
        let width = (galley.size().x + Space::LG * 2.0).min(CHIP_MAX);
        let chip = egui::Rect::from_min_size(egui::pos2(x, rect.top() + Space::XS), egui::vec2(width, height));
        x += width + Space::XS;
        if chip.right() > rect.right() {
            break;
        }
        let response = ui.interact(chip, egui::Id::unique(("tray-chip", pane.to_string())), egui::Sense::click());
        let fill = if response.hovered() { tokens.tab_hover } else { tokens.tab_strip };
        let painter = ui.painter().with_clip_rect(chip);
        painter.rect_filled(chip, egui::CornerRadius::from(Space::SM), fill);
        let at = egui::pos2(chip.left() + Space::LG, chip.center().y - galley.size().y / 2.0);
        painter.galley(at, galley, tokens.tab_inactive_text);
        if response.on_hover_text("Restore this pane").clicked() {
            clicked = Some(*pane);
        }
    }
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rects_round_trip() {
        let rect = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(300.0, 200.0));
        assert_eq!(to_egui(to_core(rect)), rect);
    }

    #[test]
    fn a_floating_pane_follows_its_area_and_drags_inside_it() {
        let area = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(1000.0, 500.0));
        let frame = float_frame(area, FloatRect::centred());
        assert_eq!(frame, egui::Rect::from_min_size(egui::pos2(300.0, 150.0), egui::vec2(600.0, 300.0)));
        let moved = float_dragged(area, FloatRect::centred(), egui::vec2(100.0, 0.0), false);
        assert!((moved.x - 0.3).abs() < 1e-9 && moved.width == 0.6);
        let past = float_dragged(area, FloatRect::centred(), egui::vec2(5000.0, 5000.0), false);
        assert!((past.x - 0.4).abs() < 1e-9 && (past.y - 0.4).abs() < 1e-9, "stays inside the area");
        let grown = float_dragged(area, FloatRect::centred(), egui::vec2(100.0, -50.0), true);
        assert!((grown.width - 0.7).abs() < 1e-9 && (grown.height - 0.5).abs() < 1e-9);
        assert_eq!((grown.x, grown.y), (0.2, 0.2));
    }

    #[test]
    fn panel_cards_share_the_pane() {
        let rect = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 208.0));
        let cards = panel_cards(rect, &[1.0, 1.0], 8.0);
        assert_eq!(cards[0], egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0)));
        assert_eq!(cards[1].top(), 108.0);
        assert_eq!(cards[1].bottom(), 208.0);
        assert!(panel_cards(rect, &[], 8.0).is_empty());
        let weighted = panel_cards(rect, &[3.0, 1.0], 8.0);
        // A quarter would be 50: the card keeps its minimum.
        assert_eq!((weighted[0].height(), weighted[1].height()), (200.0 - PANEL_CARD_MIN, PANEL_CARD_MIN));
    }

    #[test]
    fn an_unset_card_weight_takes_the_mean() {
        assert_eq!(card_weights(&[None, None]), vec![1.0, 1.0]);
        assert_eq!(card_weights(&[Some(100.0), Some(300.0), None]), vec![100.0, 300.0, 200.0]);
        assert_eq!(card_weights(&[Some(f64::NAN), Some(2.0)]), vec![2.0, 2.0]);
    }

    #[test]
    fn a_card_divider_trades_height_between_its_neighbours_only() {
        let heights = [200.0, 200.0, 100.0];
        assert_eq!(traded(&heights, 0, 50.0), vec![250.0, 150.0, 100.0]);
        assert_eq!(traded(&heights, 0, 500.0), vec![400.0 - PANEL_CARD_MIN, PANEL_CARD_MIN, 100.0]);
        assert_eq!(traded(&heights, 1, -500.0), vec![200.0, PANEL_CARD_MIN, 300.0 - PANEL_CARD_MIN]);
        assert_eq!(traded(&heights, 2, 10.0), heights.to_vec());
    }

    #[test]
    fn the_handle_is_the_bottom_right_corner() {
        let body = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 100.0));
        assert!(resize_handle(body).contains(egui::pos2(195.0, 95.0)));
        assert!(!resize_handle(body).contains(egui::pos2(100.0, 50.0)));
    }
}

/// The narrowest a pane holding only the workspace list gets: an open
/// sidebar's minimum, so its rows never squeeze.
pub const LIST_MIN: f64 = boo_plugin::style::Size::SIDEBAR_MIN as f64;

/// `tree` after a drag of `divider`, with a pane that holds only the
/// workspace list (`list_only`) kept at least [`LIST_MIN`] wide.
pub fn hold_list_min(tree: SplitTree, divider: &Divider, list_only: impl Fn(Id) -> bool) -> SplitTree {
    let span = divider.span.width;
    if divider.direction != SplitDirection::Horizontal || span <= 2.0 * LIST_MIN {
        return tree;
    }
    let mut node = &tree;
    for &second in &divider.path {
        let SplitTree::Split { first: a, second: b, .. } = node else { return tree };
        node = if second { b } else { a };
    }
    let SplitTree::Split { first, second, ratio, .. } = node else { return tree };
    let min = LIST_MIN / span;
    let held = match (&**first, &**second) {
        (SplitTree::Leaf(id), _) if list_only(*id) && *ratio < min => min,
        (_, SplitTree::Leaf(id)) if list_only(*id) && *ratio > 1.0 - min => 1.0 - min,
        _ => return tree,
    };
    with_ratio(&tree, &divider.path, held)
}

#[cfg(test)]
mod list_min_tests {
    use super::*;

    fn split(ratio: f64) -> (SplitTree, Divider, Id, Id) {
        let (a, b) = (Id::new(), Id::new());
        let tree = SplitTree::split(SplitDirection::Horizontal, SplitTree::Leaf(a), SplitTree::Leaf(b), ratio);
        let divider = dividers(&tree, boo_core::Rect::new(0.0, 0.0, 1000.0, 500.0)).remove(0);
        (tree, divider, a, b)
    }

    fn ratio(tree: &SplitTree) -> f64 {
        match tree {
            SplitTree::Split { ratio, .. } => *ratio,
            SplitTree::Leaf(_) => panic!("a split"),
        }
    }

    #[test]
    fn a_workspace_list_pane_keeps_its_minimum() {
        let (tree, divider, a, _) = split(0.1);
        assert_eq!(ratio(&hold_list_min(tree, &divider, |id| id == a)), LIST_MIN / 1000.0);
        let (tree, divider, _, b) = split(0.9);
        assert_eq!(ratio(&hold_list_min(tree, &divider, |id| id == b)), 1.0 - LIST_MIN / 1000.0);
    }

    #[test]
    fn wide_or_other_panes_keep_the_drag() {
        let (tree, divider, a, _) = split(0.4);
        assert_eq!(ratio(&hold_list_min(tree, &divider, |id| id == a)), 0.4);
        let (tree, divider, _, _) = split(0.1);
        assert_eq!(ratio(&hold_list_min(tree, &divider, |_| false)), 0.1);
    }
}
