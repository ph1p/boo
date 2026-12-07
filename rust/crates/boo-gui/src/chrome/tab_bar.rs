//! A pane's tabs. [`HorizontalTabBar`] is the strip along the top of each
//! pane; [`StandardTabBar`] switches to the vertical list when the
//! `tabOverflowMode` setting asks for it. Both draw tab groups (a chip
//! before each group's tabs) and start tab drags through [`super::tab_drag`].
//!
//! Tabs are rounded pills floating on the pane's own fill: the active one
//! filled and outlined, idle ones bare until hovered. A running agent shows
//! as a spinner (working) or a colored dot in place of the tab's icon. Tabs
//! shrink before the strip scrolls; an overflowing strip fades at its
//! scrolled ends and gets a chevron menu listing every tab. A new-tab
//! button follows the last tab, and the pane's own actions (split, more)
//! sit at the right end.

use std::time::Duration;

use boo_core::agents::State;
use boo_core::content::ContentType;
use boo_core::pane::{Pane, TabGroup};
use boo_core::Id;
use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::style::{paint_icon, Button, Icon, IconSize, Motion, Radius, Size, Space, Type};
use eframe::egui::{self, pos2, vec2, Color32, FontId, PointerButton, Pos2, Sense, Shape, Stroke, Vec2};

use super::edge_fade::EdgeFade;
use super::key_hints::{self, Place};
use super::{ChromeAction, Cx};
use crate::actions;
use crate::keys::Action;

/// What a tab shows: its process icon, title and agent state. Tabs and the
/// ghost of a dragged tab paint it the same way ([`paint_face`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub label: String,
    pub icon: Icon,
    /// The page's own icon (a browser tab's favicon), drawn in place of `icon`.
    pub favicon: Option<egui::TextureId>,
    pub state: Option<State>,
    /// The tab's profile badge, drawn after the title.
    pub badge: Option<String>,
    /// The profile's tab color: tints the badge and underlines the tab.
    pub accent: Option<Color32>,
}

/// Draws one pane's tabs and turns clicks into [`ChromeAction`]s.
pub trait TabBar {
    /// Splits a pane's rect into the tab strip and the body for its content.
    fn split(&self, pane: egui::Rect) -> (egui::Rect, egui::Rect);
    /// [`TabBar::split`] for a bar whose shape follows the settings and
    /// `pane`'s tabs (a wrapped strip grows a row at a time).
    fn split_for(&self, _ui: &egui::Ui, rect: egui::Rect, _pane: &Pane, _cx: &Cx) -> (egui::Rect, egui::Rect) {
        self.split(rect)
    }
    /// Draws `pane`'s tabs in `bar`; `focused`: the pane has focus.
    fn show(&mut self, ui: &mut egui::Ui, bar: egui::Rect, pane: &Pane, focused: bool, cx: &Cx) -> Vec<ChromeAction>;
    /// Runs once a frame after every pane drew (a tab drag resolves here).
    fn finish(&mut self, _ui: &mut egui::Ui, _cx: &Cx) -> Vec<ChromeAction> {
        Vec::new()
    }
}

/// Whether tab groups draw (chips, tints, collapsing).
pub const GROUPS: bool = cfg!(feature = "tab-groups");

/// One entry of a tab strip, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripItem {
    /// A group's chip, before its first tab.
    Group(Id),
    /// A visible tab, by index.
    Tab(usize),
}

/// The strip's entries. With `groups`, each run of grouped tabs gets a chip
/// and a collapsed group shows only its chip; without, every tab shows.
pub fn strip_items(pane: &Pane, groups: bool) -> Vec<StripItem> {
    let mut items = Vec::new();
    let mut previous = None;
    for (index, tab) in pane.tabs().iter().enumerate() {
        let group = if groups { pane.group(tab.group_id) } else { None };
        if let Some(group) = group {
            if previous != Some(group.id) {
                items.push(StripItem::Group(group.id));
            }
            if !group.is_collapsed {
                items.push(StripItem::Tab(index));
            }
        } else {
            items.push(StripItem::Tab(index));
        }
        previous = group.map(|group| group.id);
    }
    items
}

/// Tabs side by side above the pane, each as wide as its title (within
/// `min..=preferred`), shrinking evenly as more open, then scrolling.
#[derive(Clone, Copy, Debug)]
pub struct HorizontalTabBar {
    pub height: f32,
    /// Widest a tab gets, however long its title.
    pub preferred: f32,
    /// Narrowest a tab gets before the strip scrolls.
    pub min: f32,
}

impl Default for HorizontalTabBar {
    fn default() -> Self {
        HorizontalTabBar { height: Size::TAB, preferred: 200.0, min: 100.0 }
    }
}

/// How a horizontal strip lays out its tabs.
#[derive(Clone, Debug, PartialEq)]
pub struct StripLayout {
    /// Width of each tab slot, in strip order.
    pub tab_widths: Vec<f32>,
    /// Length of every chip and tab together.
    pub content: f32,
    /// Whether the content overflows: the strip scrolls and shows its menu.
    pub overflow: bool,
}

/// Lays out tabs that would like `natural` points each and `chips` points
/// of group chips in `available` points. Every tab keeps its natural width,
/// up to `max`; short of room, the widest shrink first toward one
/// shared cap, never below `min`. Past that the strip overflows and gives
/// `button` points to its menu.
///
/// `active` is the active tab's slot and the extra points its close button
/// costs: it shrinks like the others, then gets those points on top, so its
/// title is not cut shorter than theirs.
pub fn strip_layout(
    available: f32,
    chips: f32,
    natural: &[f32],
    min: f32,
    max: f32,
    button: f32,
    active: Option<(usize, f32)>,
) -> StripLayout {
    let extra = |index: usize| active.filter(|(slot, _)| *slot == index).map_or(0.0, |(_, extra)| extra);
    let reserved = active.filter(|(slot, _)| *slot < natural.len()).map_or(0.0, |(_, extra)| extra);
    // `min` only floors shrinking: a short title keeps its short tab.
    let wanted: Vec<f32> =
        natural.iter().enumerate().map(|(index, width)| (width.min(max) - extra(index)).max(0.0)).collect();
    let fit = |room: f32| -> Vec<f32> {
        let cap = shared_cap(&wanted, (room - chips - reserved).max(0.0)).max(min);
        wanted.iter().enumerate().map(|(index, width)| width.min(cap) + extra(index)).collect()
    };
    let tabs = fit(available);
    let content = chips + tabs.iter().sum::<f32>();
    if content <= available + 0.5 {
        return StripLayout { tab_widths: tabs, content, overflow: false };
    }
    let tabs = fit((available - button).max(0.0));
    let content = chips + tabs.iter().sum::<f32>();
    StripLayout { tab_widths: tabs, content, overflow: true }
}

/// The largest cap that, applied to every one of `widths`, fits them in
/// `room`; the widest of them when they already fit.
pub(crate) fn shared_cap(widths: &[f32], room: f32) -> f32 {
    let mut sorted = widths.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let mut used = 0.0;
    for (index, width) in sorted.iter().enumerate() {
        let left = sorted.len() - index;
        // Every tab from here on is at least `width`: cap them all equally.
        if used + width * left as f32 > room {
            return (room - used) / left as f32;
        }
        used += width;
    }
    sorted.last().copied().unwrap_or(0.0)
}

/// `offset` kept within a strip whose `content` scrolls in `view` points.
pub fn clamp_scroll(offset: f32, content: f32, view: f32) -> f32 {
    offset.clamp(0.0, (content - view).max(0.0))
}

/// The smallest scroll from `offset` that shows `start..end` in `view`.
pub fn reveal(offset: f32, start: f32, end: f32, view: f32) -> f32 {
    if start < offset {
        start
    } else if end > offset + view {
        (end - view).min(start)
    } else {
        offset
    }
}

/// The icon for a tab showing `content`; `category` is its foreground
/// process category, `agent`: an agent runs in it.
pub fn tab_icon(content: ContentType, category: Option<&str>, agent: bool) -> Icon {
    match content {
        ContentType::Terminal if agent || category == Some("ai") => Icon::Bot,
        ContentType::Terminal => Icon::SquareTerminal,
        ContentType::Browser => Icon::Globe,
        ContentType::Editor => Icon::FileCode,
        ContentType::ImageViewer => Icon::FileImage,
        ContentType::PdfViewer | ContentType::MarkdownPreview => Icon::FileText,
        ContentType::PluginView => Icon::Puzzle,
        ContentType::CastPlayer => Icon::SquarePlay,
        ContentType::VideoPlayer => Icon::Film,
    }
}

/// A strip's scroll, kept between frames per pane.
#[derive(Clone, Copy, Debug, Default)]
struct StripScroll {
    offset: f32,
    /// The active tab and tab count the scroll last revealed for.
    active: Option<Id>,
    count: usize,
}

/// Space between the bar's edges and its pills and buttons.
const STRIP_PAD: f32 = Space::XS;
/// Space after each pill (part of its slot, so slots stay contiguous).
const PILL_GAP: f32 = Space::XXS;
/// The new-tab, overflow and pane buttons.
const BUTTON: f32 = Size::CONTROL_SM;
/// How far a scrolled strip and a cut-off title fade out.
const FADE: f32 = Space::XL;

impl TabBar for HorizontalTabBar {
    fn split(&self, pane: egui::Rect) -> (egui::Rect, egui::Rect) {
        let bottom = (pane.top() + self.height).min(pane.bottom());
        let bar = egui::Rect::from_min_max(pane.min, pos2(pane.right(), bottom));
        let body = egui::Rect::from_min_max(pos2(pane.left(), bottom), pane.max);
        (bar, body)
    }

    fn show(&mut self, ui: &mut egui::Ui, bar: egui::Rect, pane: &Pane, focused: bool, cx: &Cx) -> Vec<ChromeAction> {
        let ctx = ui.ctx().clone();
        crate::digits::mark(ui, bar, crate::digits::Level::Tabs);
        // No fill and no hairline of its own: the bar is part of the pane
        // island, and the active pill alone marks it off.
        let mid = bar.center().y;
        let mut actions = Vec::new();

        // The pane's buttons, right to left: more, split down, split right.
        // They come first so the tabs know their room.
        let buttons = pane_button_rects(bar.right(), mid);
        let split = buttons.right;
        pane_buttons(ui, buttons, pane, focused, cx, &mut actions);

        let items = strip_items(pane, GROUPS);
        let widths: Vec<(Id, f32)> = items
            .iter()
            .filter_map(|item| match *item {
                StripItem::Group(id) => pane.group(Some(id)).map(|group| (id, chip_width(ui, pane, group))),
                StripItem::Tab(_) => None,
            })
            .collect();
        let chip_width = |id: Id| widths.iter().find(|(group, _)| *group == id).map_or(0.0, |(_, width)| *width);
        let chips: f32 = widths.iter().map(|(_, width)| width).sum();
        let natural: Vec<f32> = items
            .iter()
            .filter_map(|item| match *item {
                StripItem::Tab(index) => Some(natural_width(ui, pane, index, cx)),
                StripItem::Group(_) => None,
            })
            .collect();
        let count = natural.len();
        // The tabs share what is left after the new-tab button; overflowing,
        // they also give up room for the chevron.
        let left = bar.left() + STRIP_PAD;
        let right = split.left() - Space::SM;
        let new_tab = BUTTON + PILL_GAP;
        let available = (right - left - new_tab).max(0.0);
        let active = items
            .iter()
            .filter(|item| matches!(item, StripItem::Tab(_)))
            .position(|item| *item == StripItem::Tab(pane.active_tab_index().unwrap_or(usize::MAX)))
            .map(|slot| (slot, trailing(true) - trailing(false)));
        let layout = strip_layout(available, chips, &natural, self.min, self.preferred, BUTTON + PILL_GAP, active);
        let view_right = if layout.overflow { left + available - BUTTON - PILL_GAP } else { left + available };
        let view = egui::Rect::from_min_max(pos2(left, bar.top()), pos2(view_right.max(left), bar.bottom()));

        // Each item's start and length along the strip, before scrolling.
        let mut x = 0.0;
        let mut tab_widths = layout.tab_widths.iter().copied();
        let spans: Vec<(StripItem, f32, f32)> = items
            .iter()
            .map(|&item| {
                let length = match item {
                    StripItem::Group(id) => chip_width(id),
                    StripItem::Tab(_) => tab_widths.next().unwrap_or(self.min),
                };
                let span = (item, x, length);
                x += length;
                span
            })
            .collect();

        #[cfg(feature = "tab-drag")]
        let dragging = super::tab_drag::is_dragging(&ctx);
        #[cfg(not(feature = "tab-drag"))]
        let dragging = false;
        let scroll_id = egui::Id::unique(("boo.tab_strip.scroll", pane.id));
        let mut scroll: StripScroll = ctx.data(|data| data.get_temp(scroll_id)).unwrap_or_default();
        if layout.overflow && !dragging && ui.rect_contains_pointer(view) {
            let delta = ui.input(|input| input.smooth_scroll_delta);
            scroll.offset -= if delta.x != 0.0 { delta.x } else { delta.y };
        }
        #[cfg(feature = "tab-drag")]
        {
            scroll.offset += super::tab_drag::autoscroll(&ctx, view, false);
        }
        let active = pane.active_tab_index().map(|index| pane.tabs()[index].id);
        if active != scroll.active || count != scroll.count {
            let span = pane.active_tab_index().and_then(|active| {
                spans.iter().find(|(item, _, _)| *item == StripItem::Tab(active)).map(|(_, start, len)| (*start, *len))
            });
            if let Some((start, length)) = span {
                scroll.offset = reveal(scroll.offset, start, start + length, view.width());
            }
            scroll.active = active;
            scroll.count = count;
        }
        scroll.offset = clamp_scroll(scroll.offset, layout.content, view.width());
        ctx.data_mut(|data| data.insert_temp(scroll_id, scroll));

        let shown: Vec<(usize, Id)> = items
            .iter()
            .filter_map(|item| match *item {
                StripItem::Tab(index) => Some((index, pane.tabs()[index].id)),
                StripItem::Group(_) => None,
            })
            .collect();
        #[cfg(feature = "tab-drag")]
        let slide = {
            // Tabs slide by the dragged tab's width; one from another pane
            // opens an average slot.
            let dragged = super::tab_drag::dragged_tab(&ctx);
            let own = shown.iter().position(|(_, id)| Some(*id) == dragged).and_then(|at| layout.tab_widths.get(at));
            let average = layout.tab_widths.iter().sum::<f32>() / layout.tab_widths.len().max(1) as f32;
            super::tab_drag::offsets(&ctx, pane.id, &shown, own.copied().unwrap_or(average))
        };
        #[cfg(not(feature = "tab-drag"))]
        let slide = vec![0.0; shown.len()];

        let mut strip = ui.new_child(egui::UiBuilder::new().max_rect(view));
        strip.set_clip_rect(view.intersect(ui.clip_rect()));
        let layer = strip.painter().layer_id();
        let from = EdgeFade::mark(&ctx, layer);
        let mut slots = Vec::new();
        let mut tab = 0;
        for &(item, start, length) in &spans {
            let left = view.left() + start - scroll.offset;
            let rect = egui::Rect::from_min_size(pos2(left, bar.top()), vec2(length, bar.height()));
            match item {
                StripItem::Group(id) => {
                    let Some(group) = pane.group(Some(id)) else { continue };
                    if rect.intersects(view) {
                        draw_chip(&mut strip, rect, pane, group, false, cx, &mut actions);
                    }
                }
                StripItem::Tab(index) => {
                    let slid = rect.translate(vec2(slide.get(tab).copied().unwrap_or(0.0), 0.0));
                    tab += 1;
                    if rect.intersects(view) {
                        slots.push((index, rect));
                    }
                    if focused && slid.intersects(view) {
                        key_hints::register_tab(&ctx, slid.intersect(view), index, pane.tabs().len(), cx.model.mac);
                    }
                    if !slid.intersects(view) {
                        continue;
                    }
                    draw_tab(
                        &mut strip,
                        TabCell { pane, index, rect: slid, focused, vertical: false },
                        cx,
                        &mut actions,
                    );
                }
            }
        }
        // A scrolled strip fades out at the ends that hide tabs.
        let fade = EdgeFade {
            left: view.left(),
            right: view.right(),
            width: FADE,
            fade_left: layout.overflow && scroll.offset > 0.5,
            fade_right: layout.overflow && scroll.offset < layout.content - view.width() - 0.5,
        };
        fade.apply(&ctx, layer, from);

        // New tab: right after the last tab, or pinned past the strip.
        let after = (view.left() + layout.content - scroll.offset).min(view.right()) + PILL_GAP;
        let plus = egui::Rect::from_min_size(pos2(after, mid - BUTTON / 2.0), Vec2::splat(BUTTON));
        new_tab_button(ui, plus, pane, focused, cx, &mut actions);
        if layout.overflow {
            let chevron = plus.translate(vec2(BUTTON + PILL_GAP, 0.0));
            overflow_menu(ui, chevron, pane, &mut actions);
        }
        #[cfg(feature = "tab-drag")]
        super::tab_drag::record(&ctx, pane, view, slots, false);
        #[cfg(not(feature = "tab-drag"))]
        let _ = slots;
        actions
    }
}

/// How a wrapped strip lays out its items in rows.
#[derive(Clone, Debug, PartialEq)]
pub struct WrapLayout {
    /// Each item's row and start along it; `None`: cut off past the last row.
    pub places: Vec<Option<(usize, f32)>>,
    /// The new-tab button's row and start.
    pub plus: (usize, f32),
    /// Each item's drawn length: its own, cut to what its row has left.
    pub widths: Vec<f32>,
    /// Rows the strip takes.
    pub rows: usize,
    /// Items were cut off: the last row ends in the tab menu.
    pub overflow: bool,
}

/// Flows items `widths` long into rows: `first` points on the first row
/// (the pane's buttons take the rest), `rest` on each row after it. The
/// new-tab button (`button` points) follows the last item. Past `max_rows`
/// the items that do not fit are cut off, and the last row keeps room for
/// the new-tab button and the tab menu after it.
///
/// No item runs past its row: one longer than a whole row is cut to it (its
/// title ends in an ellipsis), so it never slides under the pane's buttons.
/// A first row too short for even a narrow tab stays empty when the rows
/// below have more room.
pub fn wrap_layout(widths: &[f32], first: f32, rest: f32, button: f32, max_rows: usize) -> WrapLayout {
    let room = |row: usize| if row == 0 { first } else { rest };
    let max_rows = max_rows.max(1);
    let mut places = Vec::with_capacity(widths.len());
    let mut drawn = Vec::with_capacity(widths.len());
    let skip_first = !widths.is_empty() && first < MIN_WRAPPED_TAB && rest > first && max_rows > 1;
    let (mut row, mut x) = (usize::from(skip_first), 0.0);
    for &width in widths {
        if x > 0.0 && x + width > room(row) + 0.5 {
            row += 1;
            x = 0.0;
        }
        let width = width.min(room(row) - x).max(0.0);
        places.push(Some((row, x)));
        drawn.push(width);
        x += width;
    }
    let plus = if x > 0.0 && x + button > room(row) + 0.5 { (row + 1, 0.0) } else { (row, x) };
    if plus.0 < max_rows {
        return WrapLayout { places, plus, widths: drawn, rows: plus.0 + 1, overflow: false };
    }
    let last = max_rows - 1;
    let limit = room(last) - 2.0 * button;
    let mut end = 0.0_f32;
    for (place, &width) in places.iter_mut().zip(&drawn) {
        match *place {
            Some((row, _)) if row < last => {}
            Some((row, x)) if row == last && x + width <= limit + 0.5 => end = x + width,
            _ => *place = None,
        }
    }
    WrapLayout { places, plus: (last, end), widths: drawn, rows: max_rows, overflow: true }
}

/// The narrowest tab worth starting a wrapped strip's first row with: its
/// icon, a few characters and the close button.
const MIN_WRAPPED_TAB: f32 = 72.0;

/// The largest share of a pane's height a wrapped strip takes.
const WRAP_MAX_FRACTION: f32 = 0.4;

impl HorizontalTabBar {
    /// How far apart a wrapped strip's rows are: a row's pills sit as far
    /// below the row above as the bar's edge.
    fn row_pitch(&self) -> f32 {
        self.height - Space::XS
    }

    /// A wrapped strip's height with `rows` rows.
    fn wrapped_height(&self, rows: usize) -> f32 {
        self.height + rows.saturating_sub(1) as f32 * self.row_pitch()
    }

    /// The rows a wrapped strip may take in a pane `height` tall.
    fn max_rows(&self, height: f32) -> usize {
        ((height * WRAP_MAX_FRACTION - self.height) / self.row_pitch()).floor().max(0.0) as usize + 1
    }

    /// `pane`'s strip items, their lengths, and how they wrap in a bar
    /// spanning `left..right`.
    fn wrap_plan(
        &self,
        ui: &egui::Ui,
        (left, right): (f32, f32),
        max_rows: usize,
        pane: &Pane,
        cx: &Cx,
    ) -> (Vec<StripItem>, Vec<f32>, WrapLayout) {
        let items = strip_items(pane, GROUPS);
        let widths: Vec<f32> = items
            .iter()
            .map(|item| match *item {
                StripItem::Group(id) => pane.group(Some(id)).map_or(0.0, |group| chip_width(ui, pane, group)),
                StripItem::Tab(index) => natural_width(ui, pane, index, cx).min(self.preferred),
            })
            .collect();
        let start = left + STRIP_PAD;
        let first = pane_button_rects(right, 0.0).right.left() - Space::SM - start;
        let rest = right - STRIP_PAD - start;
        let layout = wrap_layout(&widths, first.max(0.0), rest.max(0.0), BUTTON + PILL_GAP, max_rows);
        (items, widths, layout)
    }

    /// [`TabBar::split`] for a wrapped strip: as many rows as `pane`'s tabs
    /// need, up to [`WRAP_MAX_FRACTION`] of the pane.
    pub fn split_wrapped(&self, ui: &egui::Ui, rect: egui::Rect, pane: &Pane, cx: &Cx) -> (egui::Rect, egui::Rect) {
        let max_rows = self.max_rows(rect.height());
        let (_, _, layout) = self.wrap_plan(ui, (rect.left(), rect.right()), max_rows, pane, cx);
        let bottom = (rect.top() + self.wrapped_height(layout.rows)).min(rect.bottom());
        let bar = egui::Rect::from_min_max(rect.min, pos2(rect.right(), bottom));
        let body = egui::Rect::from_min_max(pos2(rect.left(), bottom), rect.max);
        (bar, body)
    }

    /// Draws `pane`'s tabs in rows: every tab at its natural width (up to
    /// `preferred`), wrapping onto a new row instead of shrinking or
    /// scrolling. The pane's buttons stay on the first row.
    pub fn show_wrapped(
        &mut self,
        ui: &mut egui::Ui,
        bar: egui::Rect,
        pane: &Pane,
        focused: bool,
        cx: &Cx,
    ) -> Vec<ChromeAction> {
        let ctx = ui.ctx().clone();
        crate::digits::mark(ui, bar, crate::digits::Level::Tabs);
        let mut actions = Vec::new();
        let buttons = pane_button_rects(bar.right(), bar.top() + self.height / 2.0);
        pane_buttons(ui, buttons, pane, focused, cx, &mut actions);

        let rows = ((bar.height() - self.height) / self.row_pitch()).round().max(0.0) as usize + 1;
        let (items, _, layout) = self.wrap_plan(ui, (bar.left(), bar.right()), rows, pane, cx);
        let left = bar.left() + STRIP_PAD;
        let row_top = |row: usize| bar.top() + row as f32 * self.row_pitch();

        let mut strip = ui.new_child(egui::UiBuilder::new().max_rect(bar));
        strip.set_clip_rect(bar.intersect(ui.clip_rect()));
        let mut slots = Vec::new();
        for ((item, place), width) in items.iter().zip(&layout.places).zip(&layout.widths) {
            let Some((row, x)) = *place else { continue };
            let rect = egui::Rect::from_min_size(pos2(left + x, row_top(row)), vec2(*width, self.height));
            match *item {
                StripItem::Group(id) => {
                    if let Some(group) = pane.group(Some(id)) {
                        draw_chip(&mut strip, rect, pane, group, false, cx, &mut actions);
                    }
                }
                StripItem::Tab(index) => {
                    slots.push((index, rect));
                    if focused {
                        key_hints::register_tab(&ctx, rect, index, pane.tabs().len(), cx.model.mac);
                    }
                    draw_tab(&mut strip, TabCell { pane, index, rect, focused, vertical: false }, cx, &mut actions);
                }
            }
        }

        let (row, x) = layout.plus;
        let mid = row_top(row) + self.height / 2.0;
        let plus = egui::Rect::from_min_size(pos2(left + x + PILL_GAP, mid - BUTTON / 2.0), Vec2::splat(BUTTON));
        new_tab_button(ui, plus, pane, focused, cx, &mut actions);
        if layout.overflow {
            overflow_menu(ui, plus.translate(vec2(BUTTON + PILL_GAP, 0.0)), pane, &mut actions);
        }
        #[cfg(feature = "tab-drag")]
        super::tab_drag::record(&ctx, pane, bar, slots, false);
        #[cfg(not(feature = "tab-drag"))]
        let _ = slots;
        actions
    }
}

/// The pane's buttons at the end of a bar whose right edge is `right`,
/// centred on `mid`: split right, split down, more.
fn pane_button_rects(right: f32, mid: f32) -> PaneButtons {
    let more = egui::Rect::from_center_size(pos2(right - STRIP_PAD - BUTTON / 2.0, mid), Vec2::splat(BUTTON));
    let down = more.translate(vec2(-(BUTTON + PILL_GAP), 0.0));
    let split = down.translate(vec2(-(BUTTON + PILL_GAP), 0.0));
    PaneButtons { right: split, down, more }
}

/// The new-tab button at `rect`.
fn new_tab_button(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    pane: &Pane,
    focused: bool,
    cx: &Cx,
    actions: &mut Vec<ChromeAction>,
) {
    // A pane of plugin panels takes no tabs.
    if pane.is_panel_pane() {
        return;
    }
    let response = ui.put(rect, icon_button(Icon::Plus, "New Tab"));
    if focused {
        key_hints::register_action(ui.ctx(), rect, Action::NewTab, cx.model.mac, Place::Bottom);
    }
    if response.clicked() {
        actions.push(ChromeAction::FocusPane(pane.id));
        actions.push(ChromeAction::Run(Action::NewTab));
    }
}

/// A square [`BUTTON`] with an inline icon: the bar's buttons.
pub(super) fn icon_button(icon: Icon, tooltip: &str) -> Button {
    Button::icon_only(icon).square(BUTTON, IconSize::INLINE).tooltip(tooltip)
}

/// A tooltip naming `action` with its shortcut: `Split Right  ⌘D`.
pub(super) fn action_tooltip(title: &str, action: Action) -> String {
    match crate::app_commands::title_and_shortcut(action) {
        Some((_, shortcut)) => {
            format!("{title}  {}", boo_plugin::menu::shortcut_label(shortcut, cfg!(target_os = "macos")))
        }
        None => title.to_string(),
    }
}

/// Where the pane's buttons sit.
struct PaneButtons {
    right: egui::Rect,
    down: egui::Rect,
    more: egui::Rect,
}

/// The pane's own buttons at the end of the bar: split right (a vertical
/// divider), split down (a horizontal one), and a menu of the rest. Each
/// acts on this pane, so it takes focus first.
fn pane_buttons(
    ui: &mut egui::Ui,
    at: PaneButtons,
    pane: &Pane,
    focused: bool,
    cx: &Cx,
    actions: &mut Vec<ChromeAction>,
) {
    // A pane of plugin panels is no terminal: no new tab, split or more.
    if pane.is_panel_pane() {
        return;
    }
    if focused {
        let (ctx, mac) = (ui.ctx(), cx.model.mac);
        key_hints::register_action(ctx, at.right, Action::SplitRight, mac, Place::Bottom);
        key_hints::register_action(ctx, at.down, Action::SplitDown, mac, Place::Bottom);
    }
    let run = |actions: &mut Vec<ChromeAction>, action: Action| {
        actions.push(ChromeAction::FocusPane(pane.id));
        actions.push(ChromeAction::Run(action));
    };
    if ui.put(at.right, icon_button(Icon::Columns2, &action_tooltip("Split Right", Action::SplitRight))).clicked() {
        run(actions, Action::SplitRight);
    }
    if ui.put(at.down, icon_button(Icon::Rows2, &action_tooltip("Split Down", Action::SplitDown))).clicked() {
        run(actions, Action::SplitDown);
    }
    let response = ui.put(at.more, icon_button(Icon::Ellipsis, "More"));
    let owner = egui::Id::unique(("boo.pane_more", pane.id));
    if response.clicked() {
        let mac = cx.model.mac;
        let mut menu = ActionMenu::new();
        let item = |menu: &mut ActionMenu<Action>, action: Action, icon: Icon| {
            menu.add(super::pane_menu::entry(action, mac).icon(icon), action);
        };
        item(&mut menu, Action::NewTab, Icon::Plus);
        menu.separator();
        item(&mut menu, Action::SplitRight, Icon::Columns2);
        item(&mut menu, Action::SplitDown, Icon::Rows2);
        #[cfg(feature = "detached-panes")]
        item(&mut menu, Action::DetachPane, Icon::AppWindow);
        if pane.active_tab().is_some() {
            menu.separator();
            item(&mut menu, Action::CloseTab, Icon::X);
        }
        menu.show_for(ui.ctx(), owner, &response);
    }
    if let Some(action) = ActionMenu::<Action>::take(ui.ctx(), owner) {
        run(actions, action);
    }
}

/// The chevron after an overflowing strip: a menu of every tab.
fn overflow_menu(ui: &mut egui::Ui, rect: egui::Rect, pane: &Pane, actions: &mut Vec<ChromeAction>) {
    let response = ui.put(rect, icon_button(Icon::ChevronDown, "All Tabs"));
    let owner = egui::Id::unique(("boo.tab_overflow", pane.id));
    if response.clicked() {
        let mut menu = ActionMenu::new();
        for (index, tab) in pane.tabs().iter().enumerate() {
            let active = pane.active_tab_index() == Some(index);
            menu.add(
                MenuItem::new("", actions::tab_label(tab)).checked(active),
                ChromeAction::SelectTab { pane: pane.id, index },
            );
        }
        menu.show_for(ui.ctx(), owner, &response);
    }
    if let Some(action) = ActionMenu::<ChromeAction>::take(ui.ctx(), owner) {
        actions.push(action);
    }
}

/// The tab bar the standard chrome uses: the horizontal strip, wrapped into
/// rows, or the vertical list, as the workspace's effective
/// `tabOverflowMode` says.
#[derive(Clone, Copy, Debug, Default)]
pub struct StandardTabBar {
    pub horizontal: HorizontalTabBar,
    #[cfg(feature = "vertical-tabs")]
    pub vertical: super::vertical_tab_bar::VerticalTabBar,
}

/// The shape of a pane's tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabLayout {
    /// One row that scrolls (`tabOverflowMode` Scroll).
    Strip,
    /// Rows that wrap (Wrap).
    Wrap,
    /// A list beside the pane (Vertical), on its right when `right`.
    Column { right: bool },
}

/// The shown workspace's tab layout: its own settings, else the global ones.
pub fn tab_layout(cx: &Cx) -> TabLayout {
    use boo_core::settings::{TabOverflowMode, VerticalTabSide};
    let ws = Some(&cx.model.ws.settings);
    let (mode, side) = cx.core.read_settings(|settings| {
        (settings.effective_settings(ws).tab_overflow_mode, settings.effective_vertical_tab_side(ws))
    });
    match mode {
        TabOverflowMode::Scroll => TabLayout::Strip,
        TabOverflowMode::Wrap => TabLayout::Wrap,
        TabOverflowMode::Vertical if cfg!(feature = "vertical-tabs") => {
            TabLayout::Column { right: side == VerticalTabSide::Right }
        }
        TabOverflowMode::Vertical => TabLayout::Strip,
    }
}

impl TabBar for StandardTabBar {
    fn split(&self, pane: egui::Rect) -> (egui::Rect, egui::Rect) {
        self.horizontal.split(pane)
    }

    fn split_for(&self, ui: &egui::Ui, rect: egui::Rect, pane: &Pane, cx: &Cx) -> (egui::Rect, egui::Rect) {
        match tab_layout(cx) {
            TabLayout::Strip => self.horizontal.split(rect),
            TabLayout::Wrap => self.horizontal.split_wrapped(ui, rect, pane, cx),
            #[cfg(feature = "vertical-tabs")]
            TabLayout::Column { right } => {
                super::vertical_tab_bar::VerticalTabBar { right, ..self.vertical }.split(rect)
            }
            #[cfg(not(feature = "vertical-tabs"))]
            TabLayout::Column { .. } => self.horizontal.split(rect),
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, bar: egui::Rect, pane: &Pane, focused: bool, cx: &Cx) -> Vec<ChromeAction> {
        match tab_layout(cx) {
            TabLayout::Strip => self.horizontal.show(ui, bar, pane, focused, cx),
            TabLayout::Wrap => self.horizontal.show_wrapped(ui, bar, pane, focused, cx),
            #[cfg(feature = "vertical-tabs")]
            TabLayout::Column { right } => {
                self.vertical.right = right;
                self.vertical.show(ui, bar, pane, focused, cx)
            }
            #[cfg(not(feature = "vertical-tabs"))]
            TabLayout::Column { .. } => self.horizontal.show(ui, bar, pane, focused, cx),
        }
    }

    fn finish(&mut self, ui: &mut egui::Ui, cx: &Cx) -> Vec<ChromeAction> {
        finish_drag(ui, cx)
    }
}

#[cfg(feature = "tab-drag")]
fn finish_drag(ui: &egui::Ui, cx: &Cx) -> Vec<ChromeAction> {
    super::tab_drag::finish(ui, cx)
}

#[cfg(not(feature = "tab-drag"))]
fn finish_drag(_ui: &egui::Ui, _cx: &Cx) -> Vec<ChromeAction> {
    Vec::new()
}

/// Whether the shown workspace lists its tabs vertically: its own
/// `tabOverflowMode`, else the global one.
pub fn vertical_tabs(cx: &Cx) -> bool {
    use boo_core::settings::TabOverflowMode;
    cx.core.read_settings(|settings| settings.effective_settings(Some(&cx.model.ws.settings)).tab_overflow_mode)
        == TabOverflowMode::Vertical
}

/// Where and how one tab draws. `rect` is the tab's slot; the pill inside
/// it is [`pill_rect`].
pub(crate) struct TabCell<'a> {
    pub pane: &'a Pane,
    pub index: usize,
    pub rect: egui::Rect,
    pub focused: bool,
    pub vertical: bool,
}

/// How a tab's pill and face are colored.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Look {
    /// The pane's selected tab.
    pub active: bool,
    /// The pane has focus. An unfocused pane's tabs dim.
    pub focused: bool,
}

/// The pill a tab draws in its `slot`: inset from the bar's edges, with a
/// gap after it so neighbors never touch.
pub(crate) fn pill_rect(slot: egui::Rect, vertical: bool) -> egui::Rect {
    if vertical {
        slot.shrink2(vec2(Space::SM, Space::XXS))
    } else {
        egui::Rect::from_min_max(
            pos2(slot.left(), slot.top() + Space::XS),
            pos2(slot.right() - PILL_GAP, slot.bottom() - Space::XS),
        )
    }
}

/// Paints a tab's pill: the active one filled and outlined, an idle one
/// with its group's tint (if any) and the hover fill faded in by `hover`
/// (0 to 1).
pub(crate) fn paint_pill(
    painter: &egui::Painter,
    pill: egui::Rect,
    look: Look,
    hover: f32,
    group: Option<Color32>,
    cx: &Cx,
) {
    let tokens = cx.tokens;
    if look.active {
        // An unfocused pane keeps its active pill, faded toward the pane.
        let fill = if look.focused { tokens.tab_active } else { tokens.tab_active.gamma_multiply(UNFOCUSED) };
        painter.rect_filled(pill, Radius::CONTROL, fill);
        painter.rect_stroke(pill, Radius::CONTROL, Stroke::new(1.0, tokens.border), egui::StrokeKind::Inside);
        return;
    }
    if let Some(group) = group {
        painter.rect_filled(pill, Radius::CONTROL, group);
    }
    if hover > 0.0 {
        painter.rect_filled(pill, Radius::CONTROL, tokens.tab_hover.gamma_multiply(hover));
    }
}

/// Draws one tab, the same in both bars: its pill, group marker, face and
/// close button. Clicks select, the close button and a middle click close,
/// a drag moves the tab, a right click opens its menu. A dragged tab leaves
/// its place empty; its ghost follows the pointer.
pub(crate) fn draw_tab(ui: &mut egui::Ui, cell: TabCell, cx: &Cx, actions: &mut Vec<ChromeAction>) {
    let TabCell { pane, index, rect, focused, vertical } = cell;
    let tokens = cx.tokens;
    let tab = &pane.tabs()[index];
    #[cfg(feature = "tab-drag")]
    if super::tab_drag::dragged_tab(ui.ctx()) == Some(tab.id) {
        return;
    }
    let painter = ui.painter().clone();
    let look = Look { active: pane.active_tab_index() == Some(index), focused };
    let pill = pill_rect(rect, vertical);
    let sense = if cfg!(feature = "tab-drag") { Sense::click_and_drag() } else { Sense::CLICK };
    let tab_response = ui.interact(pill, egui::Id::unique(("tab", tab.id)), sense);
    let hovered = tab_response.hovered() || ui.rect_contains_pointer(pill);
    let hover = ui.ctx().animate_bool_with_time(
        egui::Id::unique(("boo.tab.hover", tab.id)),
        hovered && !look.active,
        Motion::secs(ui.ctx(), Motion::HOVER),
    );
    let group = if GROUPS { pane.group(tab.group_id) } else { None };
    paint_pill(&painter, pill, look, hover, group.map(|group| group_tint(tokens, group)), cx);
    // The group's color under the pill (beside it, when vertical).
    if let Some(group) = group {
        let marker = if vertical {
            egui::Rect::from_center_size(
                pos2(rect.left() + Space::XXS, pill.center().y),
                vec2(2.0, pill.height() - 8.0),
            )
        } else {
            let y = pill.bottom() + 1.0;
            egui::Rect::from_min_max(pos2(pill.left() + Space::SM, y), pos2(pill.right() - Space::SM, y + 2.0))
        };
        painter.rect_filled(marker, 1.0, tokens.group_color(group.color));
    }

    let close_rect = egui::Rect::from_center_size(
        pos2(pill.right() - Space::XS - Size::CLOSE / 2.0, pill.center().y),
        Vec2::splat(Size::CLOSE),
    );
    let show_close = look.active || hovered;
    let close_response = ui.interact(close_rect, egui::Id::unique(("close", tab.id)), Sense::CLICK);
    let face = face(pane, index, cx);
    // The profile's tab color along the pill's bottom edge, as Swift draws it.
    // Swift yields the spot to a progress bar; this bar draws none.
    if let Some(accent) = face.accent {
        let bar = egui::Rect::from_min_max(
            pos2(pill.left() + 8.0, pill.bottom() - 2.5),
            pos2(pill.right() - 8.0, pill.bottom() - 1.0),
        );
        painter.rect_filled(bar, 0.75, accent);
    }
    // The title runs up to the close button while it shows, else to the
    // pill's padding; past that it fades out.
    let text_right = if show_close { close_rect.left() - Space::XXS } else { pill.right() - Space::MD };
    paint_face(&painter, pill, &face, look, text_right, cx);
    // A live session recording: Swift's 6pt dot in the pill's top-left corner.
    if tab.state.is_recording {
        painter.circle_filled(pos2(pill.left() + 6.0, pill.top() + 6.0), 3.0, tokens.error);
    }
    if show_close {
        if close_response.hovered() {
            painter.rect_filled(close_rect, Radius::SM, tokens.hover_strong);
        }
        let color = if close_response.hovered() { tokens.text } else { tokens.text_muted };
        paint_icon(&painter, close_rect.center(), Icon::X, IconSize::INLINE, color);
    }
    // A release that ends a drag is not a click.
    if super::drag::any_active(ui.ctx()) {
        // Nothing: the drag handles its release.
    } else if (show_close && close_response.clicked()) || tab_response.clicked_by(PointerButton::Middle) {
        actions.push(ChromeAction::CloseTab(tab.id));
    } else if tab_response.clicked() {
        actions.push(ChromeAction::SelectTab { pane: pane.id, index });
    }
    #[cfg(feature = "tab-drag")]
    {
        super::tab_drag::track(&tab_response, pane.id, index, tab.id, face);
        super::drag::grab_on_hover(&tab_response);
    }
    if tab_response.secondary_clicked() {
        super::tab_menu::show_tab_menu(ui.ctx(), pane, index, cx);
    }
    if let Some(action) = super::tab_menu::take_tab_menu(ui.ctx()) {
        actions.push(action);
    }
}

/// A tab's face: its label, process icon and most urgent agent state.
pub(crate) fn face(pane: &Pane, index: usize, cx: &Cx) -> Face {
    let tab = &pane.tabs()[index];
    let state =
        super::workspace_list::most_urgent(cx.model.agents.iter().filter(|row| row.tab == tab.id).map(|row| row.state));
    let icon = tab_icon(tab.content_type(), tab.state.foreground_process_category.as_deref(), state.is_some());
    let favicon = boo_plugin::favicon::get(tab.id).map(|texture| texture.id());
    let (badge, accent) = profile_look(cx, tab.state.profile.as_deref());
    Face { label: actions::tab_label(tab), icon, favicon, state, badge, accent }
}

/// The longest badge a tab shows, in characters.
const BADGE_MAX_CHARS: usize = 12;
/// The gap between a title and its badge.
const BADGE_GAP: f32 = 5.0;
/// A badge's horizontal padding.
const BADGE_PAD: f32 = 4.0;
/// A badge's height.
const BADGE_HEIGHT: f32 = 15.0;

/// The badge and tab color of the profile named `name`; none when the tab
/// has no profile or the profile sets neither.
fn profile_look(cx: &Cx, name: Option<&str>) -> (Option<String>, Option<Color32>) {
    let Some(name) = name else { return (None, None) };
    cx.core.handler().with_state(|state| {
        let Some(profile) = state.profiles.iter().find(|profile| profile.name == name) else {
            return (None, None);
        };
        let badge = profile
            .badge
            .as_deref()
            .filter(|badge| !badge.is_empty())
            .map(|badge| badge.chars().take(BADGE_MAX_CHARS).collect());
        let accent = profile.tab_color.as_deref().and_then(boo_core::workspace::Rgb::from_hex).map(|rgb| {
            let byte = |channel: f64| (channel * 255.0).round() as u8;
            Color32::from_rgb(byte(rgb.red), byte(rgb.green), byte(rgb.blue))
        });
        (badge, accent)
    })
}

fn badge_font() -> FontId {
    Type::CaptionStrong.font()
}

/// The room a badge takes after the title, gap included.
fn badge_advance(painter: &egui::Painter, badge: &str) -> f32 {
    painter.layout_no_wrap(badge.to_owned(), badge_font(), Color32::WHITE).size().x.ceil() + 2.0 * BADGE_PAD + BADGE_GAP
}

/// Paints a tab's face in its `pill`: the icon (or the agent's state in
/// its place) and the title, which fades out before `text_right`.
pub(crate) fn paint_face(painter: &egui::Painter, pill: egui::Rect, face: &Face, look: Look, text_right: f32, cx: &Cx) {
    let tokens = cx.tokens;
    let mid = pill.center().y;
    let (text, icon) = match (look.active, look.focused) {
        (true, true) => (tokens.tab_active_text, tokens.tab_active_text),
        (true, false) => (tokens.text_dim, tokens.text_muted),
        (false, true) => (tokens.tab_inactive_text, tokens.text_muted),
        (false, false) => (tokens.text_muted, tokens.text_faint),
    };
    let icon_center = pos2(pill.left() + Space::MD + IconSize::INLINE / 2.0, mid);
    match face.state {
        Some(State::Working) => {
            paint_spinner(painter, icon_center, tokens.agent_state(State::Working), tokens.border);
        }
        Some(state) => {
            painter.circle_filled(icon_center, Size::DOT / 2.0, tokens.agent_state(state));
        }
        None => match face.favicon {
            Some(texture) => {
                let rect = egui::Rect::from_center_size(icon_center, egui::Vec2::splat(IconSize::INLINE));
                let uv = egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                painter.image(texture, rect, uv, egui::Color32::WHITE);
            }
            None => {
                paint_icon(painter, icon_center, face.icon, IconSize::INLINE, icon);
            }
        },
    }
    // Style guide `tab-title`: body, a real semibold when selected.
    let kind = if look.active { Type::BodyStrong } else { Type::Body };
    let font = kind.font();
    let label = super::text::drawable(painter.ctx(), &font, &face.label).into_owned();
    let left = icon_center.x + IconSize::INLINE / 2.0 + Space::ICON_GAP;
    // The badge keeps its full width; the title gives way to it.
    let badge_w = face.badge.as_deref().map_or(0.0, |badge| badge_advance(painter, badge));
    let title_right = text_right - badge_w;
    // A title too long for its pill ends in an ellipsis.
    let mut job = egui::text::LayoutJob::simple_singleline(label, font, text);
    job.wrap = egui::text::TextWrapping::truncate_at_width((title_right - left).max(0.0));
    let galley = painter.layout_job(job);
    let title_end = left + galley.size().x;
    let at = pos2(left, super::text::cap_top(&galley, kind.size(), mid));
    let clip = pill.intersect(egui::Rect::everything_left_of(title_right.max(left) + 1.0));
    painter.with_clip_rect(clip).galley(at, galley, text);
    if let (Some(badge), true) = (face.badge.as_deref(), title_right > left) {
        let color = face.accent.unwrap_or(tokens.accent);
        let galley = painter.layout_no_wrap(badge.to_owned(), badge_font(), color);
        let rect = egui::Rect::from_min_size(
            pos2(title_end + BADGE_GAP, mid - BADGE_HEIGHT / 2.0),
            vec2(galley.size().x.ceil() + 2.0 * BADGE_PAD, BADGE_HEIGHT),
        );
        painter.rect_filled(rect, 3.5, color.gamma_multiply(0.2));
        let at = pos2(rect.left() + BADGE_PAD, mid - galley.size().y / 2.0);
        painter.with_clip_rect(pill).galley(at, galley, color);
    }
}

/// How wide tab `index` would like to be: its icon, its whole title in the
/// selected weight, and the gap after the pill. Only the active tab keeps
/// room for its close button; an inactive one ends in the pill's padding
/// and shows its close button over the title's end while hovered.
fn natural_width(ui: &egui::Ui, pane: &Pane, index: usize, cx: &Cx) -> f32 {
    let Face { label, badge, .. } = face(pane, index, cx);
    let badge_w = badge.as_deref().map_or(0.0, |badge| badge_advance(ui.painter(), badge));
    let font = Type::BodyStrong.font();
    let label = super::text::drawable(ui.ctx(), &font, &label).into_owned();
    let title = ui.painter().layout_no_wrap(label, font, Color32::WHITE).size().x;
    let active = pane.active_tab_index() == Some(index);
    Space::MD + IconSize::INLINE + Space::ICON_GAP + title + badge_w + trailing(active) + PILL_GAP
}

/// The room after a tab's title: the close button's for the active tab,
/// the pill's padding for the rest.
fn trailing(active: bool) -> f32 {
    if active {
        Space::XXS + Size::CLOSE + Space::XS
    } else {
        Space::MD
    }
}

/// A working agent: an arc turning on a faint track. Asks for the next
/// frame only while it is painted, so a hidden tab costs nothing.
fn paint_spinner(painter: &egui::Painter, center: Pos2, color: Color32, track: Color32) {
    const POINTS: usize = 24;
    let radius = Size::DOT / 2.0 + 1.0;
    let stroke = 1.5;
    let ctx = painter.ctx();
    let time = ctx.input(|input| input.time) as f32;
    painter.circle_stroke(center, radius, Stroke::new(stroke, track));
    let start = time * std::f32::consts::TAU * 0.9;
    let sweep = std::f32::consts::TAU * 0.7;
    let points: Vec<Pos2> = (0..=POINTS)
        .map(|i| {
            let angle = start + sweep * i as f32 / POINTS as f32;
            center + radius * vec2(angle.cos(), angle.sin())
        })
        .collect();
    painter.add(Shape::line(points, Stroke::new(stroke, color)));
    ctx.request_repaint_after(Duration::from_millis(33));
}

/// The chip's label: the group's name, and how many tabs it hides.
fn chip_text(pane: &Pane, group: &TabGroup) -> String {
    let mut text = group.name.clone();
    if group.is_collapsed {
        let count = pane.tab_indices_in_group(group.id).len();
        text = if text.is_empty() { count.to_string() } else { format!("{text} {count}") };
    }
    text
}

/// How much of the active pill's fill an unfocused pane keeps.
const UNFOCUSED: f32 = 0.55;

/// A group's color laid thinly over the pane: its chip and idle tabs. A
/// translucent tint reads the same on light and dark panes.
fn group_tint(tokens: &super::Tokens, group: &TabGroup) -> Color32 {
    tokens.group_color(group.color).gamma_multiply(0.16)
}

/// The group color dot in a chip.
const CHIP_DOT: f32 = Size::DOT;
/// The widest a chip gets in the horizontal strip.
const CHIP_MAX_WIDTH: f32 = 160.0;

fn chip_font() -> FontId {
    Type::Body.font()
}

/// Width of a group's chip slot in the horizontal strip (its pill plus
/// the gap after it).
fn chip_width(ui: &egui::Ui, pane: &Pane, group: &TabGroup) -> f32 {
    let text = chip_text(pane, group);
    let text_width = if text.is_empty() {
        0.0
    } else {
        ui.painter().layout_no_wrap(text, chip_font(), ui.visuals().text_color()).size().x + Space::SM
    };
    (Space::MD + CHIP_DOT + text_width + Space::MD + PILL_GAP).min(CHIP_MAX_WIDTH)
}

/// Draws a group's chip (a row header when `vertical`): a pill in the
/// group's tint with its dot and name. A click collapses or expands, a
/// right click opens the group menu.
pub(crate) fn draw_chip(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    pane: &Pane,
    group: &TabGroup,
    vertical: bool,
    cx: &Cx,
    actions: &mut Vec<ChromeAction>,
) {
    use super::tab_ops::TabOp;
    let tokens = cx.tokens;
    let painter = ui.painter().clone();
    let pill = pill_rect(rect, vertical);
    let response = ui.interact(pill, egui::Id::unique(("tab-group", group.id)), Sense::CLICK);
    let hover = ui.ctx().animate_bool_with_time(
        egui::Id::unique(("boo.tab.chip", group.id)),
        response.hovered(),
        Motion::secs(ui.ctx(), Motion::HOVER),
    );
    painter.rect_filled(pill, Radius::CONTROL, group_tint(tokens, group));
    if hover > 0.0 {
        painter.rect_filled(pill, Radius::CONTROL, tokens.tab_hover.gamma_multiply(hover));
    }
    let mid = pill.center().y;
    let mut x = pill.left() + Space::MD;
    if vertical {
        let arrow = if group.is_collapsed { Icon::ChevronRight } else { Icon::ChevronDown };
        paint_icon(&painter, pos2(x + IconSize::INLINE / 2.0, mid), arrow, IconSize::INLINE, tokens.text_muted);
        x += IconSize::INLINE + Space::XS;
    }
    painter.circle_filled(pos2(x + CHIP_DOT / 2.0, mid), CHIP_DOT / 2.0, tokens.group_color(group.color));
    x += CHIP_DOT + Space::SM;
    let text = chip_text(pane, group);
    if !text.is_empty() {
        let kind = Type::Body;
        let galley = painter.layout_no_wrap(text, chip_font(), tokens.text);
        let clip = pill.intersect(egui::Rect::everything_left_of(pill.right() - Space::XS));
        let at = pos2(x, super::text::cap_top(&galley, kind.size(), mid));
        painter.with_clip_rect(clip).galley(at, galley, tokens.text);
    }
    if response.clicked() {
        actions.push(ChromeAction::Tab(TabOp::ToggleGroup { pane: pane.id, group: group.id }));
    }
    response
        .on_hover_text(Type::Body.rich(if group.is_collapsed { "Expand group" } else { "Collapse group" }))
        .context_menu(|ui| super::tab_menu::group_menu(ui, pane, group, cx, actions));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(n: usize) -> Pane {
        let mut pane = Pane::default();
        for i in 0..n {
            pane.add_tab(&format!("/tmp/t{i}"), None);
        }
        pane
    }

    #[test]
    fn only_the_active_tab_keeps_room_for_its_close_button() {
        assert_eq!(trailing(true), Space::XXS + Size::CLOSE + Space::XS);
        assert_eq!(trailing(false), Space::MD);
        assert!(trailing(false) < trailing(true));
    }

    #[test]
    fn ungrouped_tabs_are_all_items() {
        assert_eq!(strip_items(&pane(3), true), [StripItem::Tab(0), StripItem::Tab(1), StripItem::Tab(2)]);
    }

    #[test]
    fn a_group_gets_a_chip_before_its_first_tab() {
        let mut p = pane(4);
        let group = p.create_group(&[1, 2]).unwrap();
        assert_eq!(
            strip_items(&p, true),
            [StripItem::Tab(0), StripItem::Group(group), StripItem::Tab(1), StripItem::Tab(2), StripItem::Tab(3)]
        );
        // Without groups the chip goes and every tab shows.
        assert_eq!(strip_items(&p, false).len(), 4);
    }

    #[test]
    fn a_collapsed_group_shows_only_its_chip() {
        let mut p = pane(3);
        let group = p.create_group(&[0, 1]).unwrap();
        p.update_group(group, |g| g.is_collapsed = true);
        assert_eq!(strip_items(&p, true), [StripItem::Group(group), StripItem::Tab(2)]);
        assert_eq!(strip_items(&p, false).len(), 3);
    }

    #[test]
    fn adjacent_groups_each_get_a_chip() {
        let mut p = pane(4);
        let a = p.create_group(&[0, 1]).unwrap();
        let b = p.create_group(&[2, 3]).unwrap();
        let chips: Vec<_> =
            strip_items(&p, true).into_iter().filter(|item| matches!(item, StripItem::Group(_))).collect();
        assert_eq!(chips, [StripItem::Group(a), StripItem::Group(b)]);
    }

    #[test]
    fn tabs_shrink_before_the_strip_overflows() {
        // With room, each tab is as wide as its title, up to max.
        let roomy = strip_layout(1000.0, 0.0, &[60.0, 150.0, 300.0], 80.0, 240.0, 28.0, None);
        assert_eq!(roomy, StripLayout { tab_widths: vec![60.0, 150.0, 240.0], content: 450.0, overflow: false });
        // Short of room, the widest shrink to one shared width first.
        let natural = [100.0, 200.0, 240.0, 240.0];
        let shrunk = strip_layout(610.0, 0.0, &natural, 80.0, 240.0, 28.0, None);
        assert_eq!(
            shrunk,
            StripLayout { tab_widths: vec![100.0, 170.0, 170.0, 170.0], content: 610.0, overflow: false }
        );
        // Chips take their room first.
        assert_eq!(
            strip_layout(710.0, 100.0, &natural, 80.0, 240.0, 28.0, None).tab_widths,
            vec![100.0, 170.0, 170.0, 170.0]
        );
    }

    #[test]
    fn an_overflowing_strip_keeps_tabs_at_their_minimum_and_makes_room_for_its_menu() {
        let layout = strip_layout(500.0, 0.0, &[200.0; 6], 120.0, 240.0, 28.0, None);
        assert_eq!(layout, StripLayout { tab_widths: vec![120.0; 6], content: 720.0, overflow: true });
    }

    #[test]
    fn the_active_tab_gets_the_room_its_close_button_costs() {
        // Overflowing: every tab at the minimum, the active one plus its close button.
        let layout = strip_layout(500.0, 0.0, &[200.0; 6], 120.0, 240.0, 28.0, Some((2, 10.0)));
        assert_eq!(layout.tab_widths, vec![120.0, 120.0, 130.0, 120.0, 120.0, 120.0]);
        assert!(layout.overflow);
        // Shrinking: the others share the cap, the active one keeps the same title room.
        let shrunk = strip_layout(410.0, 0.0, &[200.0, 210.0, 200.0], 80.0, 240.0, 28.0, Some((1, 10.0)));
        assert_eq!(shrunk.tab_widths, vec![133.33333, 143.33333, 133.33333]);
        // With room nothing changes: the natural width already counts the button.
        let roomy = strip_layout(1000.0, 0.0, &[60.0, 150.0], 80.0, 240.0, 28.0, Some((1, 10.0)));
        assert_eq!(roomy.tab_widths, vec![60.0, 150.0]);
    }

    #[test]
    fn scrolling_stays_within_the_content() {
        assert_eq!(clamp_scroll(-10.0, 720.0, 400.0), 0.0);
        assert_eq!(clamp_scroll(500.0, 720.0, 400.0), 320.0);
        assert_eq!(clamp_scroll(100.0, 720.0, 400.0), 100.0);
        // Content that fits never scrolls.
        assert_eq!(clamp_scroll(50.0, 300.0, 400.0), 0.0);
    }

    #[test]
    fn revealing_a_tab_scrolls_the_least() {
        // Already shown: no change.
        assert_eq!(reveal(100.0, 200.0, 320.0, 400.0), 100.0);
        // Left of the view: its start lines up.
        assert_eq!(reveal(300.0, 120.0, 240.0, 400.0), 120.0);
        // Right of the view: its end lines up.
        assert_eq!(reveal(0.0, 480.0, 600.0, 400.0), 200.0);
        // Wider than the view: its start wins.
        assert_eq!(reveal(0.0, 480.0, 1000.0, 400.0), 480.0);
    }

    #[test]
    fn wrapped_tabs_fill_a_row_before_starting_the_next() {
        // 250 on the first row (the buttons take the rest), 400 after it.
        let layout = wrap_layout(&[100.0, 100.0, 100.0, 100.0], 250.0, 400.0, 30.0, 4);
        assert_eq!(layout.places, vec![Some((0, 0.0)), Some((0, 100.0)), Some((1, 0.0)), Some((1, 100.0))]);
        assert_eq!(layout.plus, (1, 200.0));
        assert_eq!(layout.rows, 2);
        assert!(!layout.overflow);
    }

    #[test]
    fn a_tab_longer_than_its_row_is_cut_to_it_and_never_runs_under_the_buttons() {
        let layout = wrap_layout(&[300.0, 50.0], 180.0, 400.0, 30.0, 4);
        assert_eq!(layout.places, vec![Some((0, 0.0)), Some((1, 0.0))]);
        assert_eq!(layout.widths, vec![180.0, 50.0]);
        let layout = wrap_layout(&[100.0, 500.0], 400.0, 400.0, 30.0, 4);
        assert_eq!(layout.widths, vec![100.0, 400.0]);
    }

    #[test]
    fn a_first_row_too_short_for_a_tab_stays_empty() {
        let layout = wrap_layout(&[120.0], 40.0, 300.0, 30.0, 4);
        assert_eq!(layout.places, vec![Some((1, 0.0))]);
        assert_eq!(layout.rows, 2);
        // One row only: the tab goes to the overflow menu, not under the buttons.
        let layout = wrap_layout(&[120.0], 40.0, 300.0, 30.0, 1);
        assert_eq!(layout.places, vec![None]);
        assert!(layout.overflow);
    }

    #[test]
    fn the_new_tab_button_wraps_when_its_row_is_full() {
        let layout = wrap_layout(&[100.0, 100.0], 210.0, 210.0, 30.0, 4);
        assert_eq!(layout.plus, (1, 0.0));
        assert_eq!(layout.rows, 2);
    }

    #[test]
    fn past_its_last_row_a_wrapped_strip_cuts_tabs_off_and_keeps_its_buttons() {
        let layout = wrap_layout(&[100.0; 6], 200.0, 200.0, 30.0, 2);
        assert!(layout.overflow);
        assert_eq!(layout.rows, 2);
        // The last row keeps room for the new-tab button and the menu.
        assert_eq!(&layout.places[..4], &[Some((0, 0.0)), Some((0, 100.0)), Some((1, 0.0)), None]);
        assert_eq!(layout.plus, (1, 100.0));
        assert_eq!(&layout.places[4..], &[None, None]);
    }

    #[test]
    fn tab_icons_follow_content_and_process() {
        assert_eq!(tab_icon(ContentType::Terminal, None, false), Icon::SquareTerminal);
        assert_eq!(tab_icon(ContentType::Terminal, Some("ai"), false), Icon::Bot);
        assert_eq!(tab_icon(ContentType::Terminal, Some("shell"), true), Icon::Bot);
        assert_eq!(tab_icon(ContentType::Browser, Some("ai"), true), Icon::Globe);
        assert_eq!(tab_icon(ContentType::MarkdownPreview, None, false), Icon::FileText);
        assert_eq!(tab_icon(ContentType::VideoPlayer, None, false), Icon::Film);
    }
}
