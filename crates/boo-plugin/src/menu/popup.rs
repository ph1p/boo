//! The egui context menu: the fallback where no native menu exists (Linux)
//! and the reference look of a Boo menu.
//!
//! The host opens it with [`open`] for a [`MenuRequest`] and calls [`draw`]
//! once a frame after everything else, so it sits above the window. Rows are
//! [`Size::ROW`] tall in [`Type::Body`] with [`IconSize::INLINE`] icons; the
//! row under the pointer or the keyboard cursor gets the hover fill.
//!
//! Keys while it is open: Up and Down move (skipping separators and disabled
//! items), Home and End jump, Right or Return opens a submenu, Left closes
//! one, Return chooses, Escape closes the menu. A click outside closes it.

use egui::{
    Align2, Area, Context, CornerRadius, Frame, Id, Key, Modifiers, Order, Pos2, Rect, Sense, Stroke, Vec2, ViewportId,
};

use super::{deliver, first, shortcut_label, step, MenuEntry, MenuRequest};
use crate::style::{paint_icon, Icon, IconSize, Radius, Size, Space, Type};
use crate::theme::Theme;

/// The narrowest a menu gets, in points.
const MIN_WIDTH: f32 = 180.0;

#[derive(Clone, Debug)]
struct Level {
    /// Indexes of the submenus leading here from the root.
    path: Vec<usize>,
    pos: Pos2,
    cursor: Option<usize>,
}

#[derive(Clone, Debug)]
struct Popup {
    owner: Id,
    root: Vec<MenuEntry>,
    levels: Vec<Level>,
    opened: u64,
    /// The screen rects the levels took last frame, for click-outside.
    rects: Vec<Rect>,
    /// The least width of the root level: the button it hangs from.
    min_width: f32,
}

impl Popup {
    fn entries(&self, path: &[usize]) -> &[MenuEntry] {
        let mut entries = self.root.as_slice();
        for &i in path {
            match entries.get(i) {
                Some(MenuEntry::Submenu(sub)) => entries = &sub.entries,
                _ => return &[],
            }
        }
        entries
    }

    /// Opens the submenu at `index` of level `level`, beside `row`.
    fn open_child(&mut self, level: usize, index: usize, row: Rect, select_first: bool) {
        let mut path = self.levels[level].path.clone();
        path.push(index);
        if self.levels.get(level + 1).is_some_and(|l| l.path == path) {
            if select_first {
                let cursor = first(self.entries(&path));
                self.levels[level + 1].cursor = cursor;
            }
            return;
        }
        self.levels.truncate(level + 1);
        let cursor = if select_first { first(self.entries(&path)) } else { None };
        let pos = Pos2::new(row.right() + Space::XXS, row.top() - Space::XS);
        self.levels.push(Level { path, pos, cursor });
    }
}

/// The open menu of `viewport`: each window has its own.
fn state_id(viewport: ViewportId) -> Id {
    Id::unique("boo.menu.popup").with(viewport)
}

/// Opens the menu of `request` in its window, replacing any open one there.
pub fn open(ctx: &Context, request: MenuRequest) {
    let viewport = request.viewport;
    let popup = Popup {
        owner: request.owner,
        root: request.menu.entries,
        levels: vec![Level { path: Vec::new(), pos: request.pos, cursor: None }],
        opened: ctx.cumulative_frame_nr(),
        rects: Vec::new(),
        min_width: request.anchor.map_or(0.0, |a| a.width()),
    };
    ctx.data_mut(|d| d.insert_temp(state_id(viewport), popup));
    ctx.request_repaint_of(viewport);
}

/// Whether a menu is open in the current window: the host keeps keys from
/// the terminal meanwhile.
pub fn is_open(ctx: &Context) -> bool {
    // Outside the closure: `data` holds the context lock.
    let id = state_id(ctx.viewport_id());
    ctx.data(|d| d.get_temp::<Popup>(id).is_some())
}

/// Closes the current window's open menu without a choice.
pub fn close(ctx: &Context) {
    close_in(ctx, ctx.viewport_id());
}

/// Closes `viewport`'s open menu without a choice.
pub fn close_in(ctx: &Context, viewport: ViewportId) {
    super::take_temp::<Popup>(ctx, state_id(viewport));
}

/// Draws the current window's open menu, if any, and handles its keys and
/// clicks. Call once a frame in every window, after the rest of it.
pub fn draw(ctx: &Context) {
    let viewport = ctx.viewport_id();
    let Some(mut popup) = super::take_temp::<Popup>(ctx, state_id(viewport)) else { return };
    let theme = Theme::of(ctx);
    let mut chosen: Option<String> = None;
    let mut closed = keys(ctx, &mut popup, &mut chosen);

    let mut rects = Vec::new();
    let mut level = 0;
    while !closed && chosen.is_none() && level < popup.levels.len() {
        let entries = popup.entries(&popup.levels[level].path).to_vec();
        let width = menu_width(ctx, &entries);
        let width = if level == 0 { width.max(popup.min_width) } else { width };
        let pos = popup.levels[level].pos;
        let area = Area::new(state_id(viewport).with(level))
            .order(Order::Foreground)
            .fixed_pos(pos)
            .constrain(true)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(theme.floating)
                    .stroke(Stroke::new(1.0, theme.border))
                    .corner_radius(Radius::corners(Radius::ISLAND))
                    .shadow(ctx.global_style().visuals.popup_shadow)
                    .inner_margin(Space::margin(Space::XS))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        let gutter = entries.iter().any(has_icon_or_check);
                        for (index, entry) in entries.iter().enumerate() {
                            if matches!(entry, MenuEntry::Separator) {
                                let (rect, _) = ui.allocate_exact_size(Vec2::new(width, Space::MD), Sense::hover());
                                let y = rect.center().y;
                                ui.painter().hline(
                                    rect.x_range().shrink(Space::SM),
                                    y,
                                    Stroke::new(1.0, theme.separator),
                                );
                                continue;
                            }
                            let (rect, response) = ui.allocate_exact_size(Vec2::new(width, Size::ROW), Sense::click());
                            let enabled = entry.selectable();
                            if enabled && response.hovered() && ui.input(|i| i.pointer.delta() != Vec2::ZERO) {
                                popup.levels[level].cursor = Some(index);
                                match entry {
                                    MenuEntry::Submenu(_) => popup.open_child(level, index, rect, false),
                                    _ => popup.levels.truncate(level + 1),
                                }
                            }
                            let active = popup.levels[level].cursor == Some(index);
                            paint_row(ui, &theme, rect, entry, active, gutter);
                            if enabled && response.clicked() {
                                match entry {
                                    MenuEntry::Item(item) => chosen = Some(item.id.clone()),
                                    MenuEntry::Submenu(_) => {
                                        popup.levels[level].cursor = Some(index);
                                        popup.open_child(level, index, rect, true);
                                    }
                                    MenuEntry::Separator => {}
                                }
                            }
                        }
                    });
            });
        rects.push(area.response.rect);
        level += 1;
    }

    if !closed && chosen.is_none() && ctx.cumulative_frame_nr() > popup.opened {
        let outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer.interact_pos().is_some_and(|p| !rects.iter().chain(&popup.rects).any(|r| r.contains(p)))
        });
        closed = outside;
    }
    if let Some(id) = chosen {
        deliver(ctx, popup.owner, id);
        closed = true;
    }
    if !closed {
        popup.rects = rects;
        ctx.data_mut(|d| d.insert_temp(state_id(viewport), popup));
    }
}

/// Handles the menu's keys; `true` when the menu closes.
fn keys(ctx: &Context, popup: &mut Popup, chosen: &mut Option<String>) -> bool {
    let pressed = |key: Key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key));
    if pressed(Key::Escape) {
        return true;
    }
    let depth = popup.levels.len() - 1;
    let entries = popup.entries(&popup.levels[depth].path).to_vec();
    let cursor = popup.levels[depth].cursor;
    if pressed(Key::ArrowDown) {
        popup.levels[depth].cursor = step(&entries, cursor, 1);
    }
    if pressed(Key::ArrowUp) {
        popup.levels[depth].cursor = step(&entries, cursor, -1);
    }
    if pressed(Key::Home) {
        popup.levels[depth].cursor = first(&entries);
    }
    if pressed(Key::End) {
        popup.levels[depth].cursor = step(&entries, None, -1);
    }
    if pressed(Key::ArrowLeft) && depth > 0 {
        popup.levels.pop();
        return false;
    }
    let open = pressed(Key::ArrowRight);
    let enter = pressed(Key::Enter) || pressed(Key::Space);
    if let Some(index) = popup.levels[depth].cursor {
        match entries.get(index) {
            Some(MenuEntry::Submenu(_)) if open || enter => {
                // The row rect is not known here: place the submenu from the
                // last frame's level rect.
                let level_rect = popup.rects.get(depth).copied().unwrap_or(Rect::NOTHING);
                let top = level_rect.top() + Space::XS + row_offset(&entries, index);
                let row = Rect::from_min_max(Pos2::new(level_rect.left(), top), Pos2::new(level_rect.right(), top));
                popup.open_child(depth, index, row, true);
            }
            Some(MenuEntry::Item(item)) if enter && item.enabled => *chosen = Some(item.id.clone()),
            _ => {}
        }
    } else if open || enter {
        popup.levels[depth].cursor = first(&entries);
    }
    false
}

/// How far down its menu the row at `index` starts.
fn row_offset(entries: &[MenuEntry], index: usize) -> f32 {
    entries[..index].iter().map(|e| if matches!(e, MenuEntry::Separator) { Space::MD } else { Size::ROW }).sum()
}

fn has_icon_or_check(entry: &MenuEntry) -> bool {
    match entry {
        MenuEntry::Item(item) => item.icon.is_some() || item.checked.is_some(),
        MenuEntry::Submenu(sub) => sub.icon.is_some(),
        MenuEntry::Separator => false,
    }
}

/// The width the widest row of `entries` needs.
fn menu_width(ctx: &Context, entries: &[MenuEntry]) -> f32 {
    let mac = cfg!(target_os = "macos");
    let gutter = if entries.iter().any(has_icon_or_check) { IconSize::INLINE + Space::ICON_GAP } else { 0.0 };
    let measure = |text: &str| {
        ctx.fonts_mut(|f| f.layout_no_wrap(text.to_string(), Type::Body.font(), egui::Color32::WHITE).size().x)
    };
    let widest = entries
        .iter()
        .map(|entry| match entry {
            MenuEntry::Item(item) => {
                let hint = item.shortcut.as_deref().map_or(0.0, |s| measure(&shortcut_label(s, mac)) + Space::XL);
                measure(&item.label) + hint
            }
            MenuEntry::Submenu(sub) => measure(&sub.label) + Space::XL + IconSize::INLINE,
            MenuEntry::Separator => 0.0,
        })
        .fold(0.0, f32::max);
    (widest + gutter + 2.0 * Space::MD).max(MIN_WIDTH)
}

fn paint_row(ui: &egui::Ui, theme: &Theme, rect: Rect, entry: &MenuEntry, active: bool, gutter: bool) {
    let painter = ui.painter();
    let enabled = entry.selectable();
    if active && enabled {
        painter.rect_filled(rect, CornerRadius::same(Radius::CONTROL as u8), theme.hover_fill);
    }
    let (label, icon, checked, destructive, hint, submenu) = match entry {
        MenuEntry::Item(item) => {
            (item.label.as_str(), item.icon, item.checked, item.destructive, item.shortcut.as_deref(), false)
        }
        MenuEntry::Submenu(sub) => (sub.label.as_str(), sub.icon, None, false, None, true),
        MenuEntry::Separator => return,
    };
    let color = if !enabled {
        theme.text_tertiary
    } else if destructive {
        theme.error
    } else {
        theme.text
    };
    let mut x = rect.left() + Space::MD;
    let y = rect.center().y;
    if gutter {
        let center = Pos2::new(x + IconSize::INLINE / 2.0, y);
        if checked == Some(true) {
            paint_icon(painter, center, Icon::Check, IconSize::INLINE, color);
        } else if let Some(icon) = icon {
            let tint = if enabled && !destructive { theme.text_secondary } else { color };
            paint_icon(painter, center, icon, IconSize::INLINE, tint);
        }
        x += IconSize::INLINE + Space::ICON_GAP;
    }
    painter.text(Pos2::new(x, y), Align2::LEFT_CENTER, label, Type::Body.font(), color);
    let right = Pos2::new(rect.right() - Space::MD, y);
    if submenu {
        let center = Pos2::new(right.x - IconSize::INLINE / 2.0, y);
        paint_icon(painter, center, Icon::ChevronRight, IconSize::INLINE, theme.text_secondary);
    } else if let Some(hint) = hint {
        let text = shortcut_label(hint, cfg!(target_os = "macos"));
        let hint_color = if enabled { theme.text_secondary } else { theme.text_tertiary };
        painter.text(right, Align2::RIGHT_CENTER, text, Type::Body.font(), hint_color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::{ContextMenu, MenuItem};

    fn request(owner: Id) -> MenuRequest {
        let menu = ContextMenu::new()
            .item(MenuItem::new("a", "A"))
            .separator()
            .submenu("More", ContextMenu::new().item(MenuItem::new("b", "B")));
        MenuRequest { owner, menu, pos: Pos2::ZERO, anchor: None, viewport: ViewportId::ROOT }
    }

    #[test]
    fn rows_below_separators_sit_lower() {
        let menu = request(Id::unique("o")).menu;
        assert_eq!(row_offset(&menu.entries, 0), 0.0);
        assert_eq!(row_offset(&menu.entries, 2), Size::ROW + Space::MD);
    }

    #[test]
    fn nested_entries_resolve_by_path() {
        let req = request(Id::unique("o"));
        let popup = Popup {
            owner: req.owner,
            root: req.menu.entries,
            levels: Vec::new(),
            opened: 0,
            rects: Vec::new(),
            min_width: 0.0,
        };
        assert_eq!(popup.entries(&[]).len(), 3);
        assert!(matches!(&popup.entries(&[2])[0], MenuEntry::Item(i) if i.id == "b"));
        assert!(popup.entries(&[0]).is_empty());
    }

    #[test]
    fn opening_and_closing_tracks_state() {
        let ctx = Context::default();
        assert!(!is_open(&ctx));
        open(&ctx, request(Id::unique("o")));
        assert!(is_open(&ctx));
        close(&ctx);
        assert!(!is_open(&ctx));
    }

    #[test]
    fn each_window_has_its_own_menu() {
        let ctx = Context::default();
        let mut other = request(Id::unique("o"));
        other.viewport = ViewportId::from_hash_of("second");
        open(&ctx, other);
        assert!(!is_open(&ctx), "the root has no menu open");
        assert!(ctx.data(|d| d.get_temp::<Popup>(state_id(ViewportId::from_hash_of("second"))).is_some()));
    }
}
