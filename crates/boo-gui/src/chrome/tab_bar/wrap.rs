use super::*;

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
                        if let Some(place) = pane.root_position(index) {
                            key_hints::register_tab(&ctx, rect, place, pane.root_count(), cx.model.mac);
                        }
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
            overflow_menu(ui, plus.translate(vec2(BUTTON + BUTTON_GAP, 0.0)), pane, &mut actions);
        }
        #[cfg(feature = "tab-drag")]
        crate::chrome::tab_drag::record(&ctx, pane, bar, slots, false);
        #[cfg(not(feature = "tab-drag"))]
        let _ = slots;
        actions
    }
}
