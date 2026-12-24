//! Settings › Status Bar: a preview of the bar to rearrange by dragging,
//! and every item the bar can show, to switch on or off. An item dragged
//! from the list onto the preview shows there; a chip dragged off the
//! preview into the list hides.

use boo_core::status_layout::{self, Arrangement, Cell, Layout};
use boo_plugin::egui::{self, pos2, vec2, Align2, CursorIcon, Rect, Sense, Stroke, Ui};
use boo_plugin::style::{paint_icon, Button, ButtonSize, Icon, IconSize, Radius, Space, Switch, Type};
use boo_plugin::{Host, StatusEntry, Theme};

use crate::form;

/// The app setting the editor reads and writes.
const KEY: &str = "statusBarLayout";
/// The preview bar and its chips.
const BAR_HEIGHT: f32 = 34.0;
const CHIP_HEIGHT: f32 = 24.0;
const CHIP_PAD: f32 = Space::SM;
const CHIP_GAP: f32 = Space::XS;
/// The least a chip shrinks to: its icon.
const MIN_CHIP: f32 = CHIP_PAD * 2.0 + IconSize::INLINE;
/// Space kept free between the left and the right chips.
const MIDDLE_GAP: f32 = Space::LG;
const EDGE: f32 = Space::SM;
/// A row of the item list.
const ROW_HEIGHT: f32 = 46.0;

/// An item being dragged, by key. Its own type, so no other drag in the
/// window lands here.
#[derive(Clone, Debug, PartialEq)]
struct Dragged(String);

/// One item the bar can show.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub key: String,
    pub name: String,
    pub description: String,
    pub icon: Icon,
}

/// Every item the bar can show, and its default arrangement: what the bar
/// published, else the built-in segments alone. Items keep the names the
/// plugins gave them, never what they show now, so the list stays put.
pub fn catalog(host: &dyn Host) -> (Arrangement, Vec<Item>) {
    let mut published = host.status_items();
    if published.is_empty() {
        published = status_layout::BUILT_IN
            .iter()
            .map(|b| StatusEntry { key: b.id.to_string(), name: b.name.to_string(), icon: None, left: b.left })
            .collect();
    }
    list(published, &host.plugins())
}

/// The items of `published`, named for the list.
fn list(published: Vec<StatusEntry>, manifests: &[boo_plugin::Manifest]) -> (Arrangement, Vec<Item>) {
    let mut defaults = Arrangement::default();
    let mut items: Vec<Item> = Vec::new();
    for entry in published {
        if entry.left { &mut defaults.left } else { &mut defaults.right }.push(entry.key.clone());
        let (mut name, description) = match plugin_of(&entry.key) {
            Some(id) => {
                let title = manifests.iter().find(|m| m.id == id).map_or(id, |m| m.name).to_string();
                // An item the plugin did not name goes by the plugin's.
                let name = if entry.name.is_empty() || entry.name == id { title.clone() } else { entry.name };
                (name, format!("Shown by the {title} plugin."))
            }
            None => (entry.name, describe(&entry.key)),
        };
        // Two items never share a name.
        let base = name.clone();
        let mut n = 1;
        while items.iter().any(|item| item.name == name) {
            n += 1;
            name = format!("{base} {n}");
        }
        // Else the plugin's own glyph, as its sidebar tab shows it.
        let glyph = || {
            let manifest = manifests.iter().find(|m| Some(m.id) == plugin_of(&entry.key))?;
            let first = manifest.icon.chars().next()?;
            Icon::ALL.iter().copied().find(|icon| icon.char() == first)
        };
        let icon = entry.icon.or_else(glyph).unwrap_or_else(|| icon(&entry.key));
        items.push(Item { description, icon, key: entry.key, name });
    }
    (defaults, items)
}

/// The plugin id of a `plugin/<id>/<n>` key.
fn plugin_of(key: &str) -> Option<&str> {
    key.strip_prefix("plugin/").and_then(|rest| rest.split('/').next())
}

/// What a built-in or script item shows, for the list; `catalog`
/// describes plugin items itself.
fn describe(key: &str) -> String {
    if let Some(built_in) = status_layout::built_in(key) {
        return built_in.description.to_string();
    }
    if key.starts_with("ipc/") {
        return "Set by a script with boo statusbar.".to_string();
    }
    String::new()
}

fn icon(key: &str) -> Icon {
    match key {
        "environment" => Icon::Globe,
        "path" => Icon::Folder,
        "process" => Icon::SquareTerminal,
        "ports" => Icon::Server,
        "pane-info" => Icon::Columns2,
        "time" => Icon::Clock,
        _ if key.starts_with("ipc/") => Icon::SquareTerminal,
        _ => Icon::Puzzle,
    }
}

/// The saved layout as the bar reads it.
fn saved(host: &dyn Host) -> Layout {
    host.app_setting(KEY).and_then(|value| Layout::from_value(&value)).unwrap_or_default()
}

/// The page body: the preview, the item list and the reset.
pub fn show(ui: &mut Ui, theme: &Theme, host: &mut dyn Host) {
    let layout = saved(host);
    let (defaults, items) = catalog(host);
    let mut next: Option<Layout> = None;
    let dragged = egui::DragAndDrop::payload::<Dragged>(ui.ctx()).map(|d| d.0.clone());
    let released = dragged.is_some() && ui.input(|i| i.pointer.any_released());
    let pointer = ui.input(|i| i.pointer.latest_pos());

    let bar = form::group(ui, theme, "Bar", |g| {
        g.block(|ui| {
            ui.label(
                Type::Caption
                    .rich("Drag items to reorder them, or onto the list below to hide them.")
                    .color(theme.text_secondary),
            );
            ui.add_space(Space::XS);
            preview(ui, theme, &layout, &defaults, &items, dragged.as_deref())
        })
    });
    let list = form::group(ui, theme, "Items", |g| {
        g.block(|ui| item_list(ui, theme, &layout, &items, dragged.as_deref(), &mut next))
    });
    form::group(ui, theme, "", |g| {
        g.row("Reset to Default", "Show every item in its default place.", |ui| {
            let default = Layout::default();
            let button = Button::secondary("Reset to Default").size(ButtonSize::Sm);
            if ui.add_enabled(layout != default, button).clicked() {
                next = Some(default);
            }
        });
    });

    if let (Some(key), Some(pointer)) = (&dragged, pointer) {
        let over_bar = bar.rect.expand2(vec2(0.0, Space::SM)).contains(pointer);
        let over_list = list.contains(pointer);
        let slot = status_layout::drop_slot(&bar.cells(), bar.inner(), pointer.x);
        let moves = status_layout::slot_moves(&bar.cells(), key, &slot);
        let shown = !layout.is_hidden(key) && bar.chips.iter().any(|c| &c.key == key);
        if released {
            if over_bar && moves {
                let mut moved = layout.clone();
                moved.drop_on_bar(&defaults, key, slot.left, slot.before.as_deref());
                next = Some(moved);
            } else if over_list && shown {
                let mut hidden = layout.clone();
                hidden.set_hidden(key, true);
                next = Some(hidden);
            }
        } else {
            let painter = ui.ctx().layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::unique("boo.settings.status-bar.drop"),
            ));
            if over_bar && moves {
                let y =
                    egui::Rangef::new(bar.rect.center().y - CHIP_HEIGHT / 2.0, bar.rect.center().y + CHIP_HEIGHT / 2.0);
                painter.vline(slot.marker, y, Stroke::new(2.0, theme.accent));
            } else if over_list && shown {
                painter.rect_stroke(list, Radius::SM, Stroke::new(2.0, theme.accent), egui::StrokeKind::Outside);
            }
            ghost(ui.ctx(), theme, &items, key, pointer);
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
    }
    if let Some(layout) = next {
        host.set_app_setting(KEY, layout.to_value());
    }
}

/// A chip drawn in the preview.
struct Chip {
    key: String,
    left: bool,
    rect: Rect,
}

/// The preview as drawn: its rect and its chips, left to right.
struct Bar {
    rect: Rect,
    chips: Vec<Chip>,
}

impl Bar {
    fn cells(&self) -> Vec<Cell<'_>> {
        self.chips.iter().map(|c| Cell { key: &c.key, left: c.left, min: c.rect.left(), max: c.rect.right() }).collect()
    }

    fn inner(&self) -> (f32, f32) {
        (self.rect.left() + EDGE, self.rect.right() - EDGE)
    }
}

/// A chip's width for `item`.
fn chip_width(ui: &Ui, item: &Item) -> f32 {
    let text = ui.painter().layout_no_wrap(item.name.clone(), Type::Caption.font(), egui::Color32::WHITE).size().x;
    CHIP_PAD * 2.0 + IconSize::INLINE + Space::XS + text
}

/// Paints a chip: its icon and name.
/// Paints the icon and the name, cut with an ellipsis to fit. Returns
/// whether the name was cut.
fn paint_chip(painter: &egui::Painter, rect: Rect, item: &Item, color: egui::Color32) -> bool {
    let mid = rect.center().y;
    let x = rect.left() + CHIP_PAD;
    paint_icon(painter, pos2(x + IconSize::INLINE / 2.0, mid), item.icon, IconSize::INLINE, color);
    let left = x + IconSize::INLINE + Space::XS;
    let room = rect.right() - CHIP_PAD - left;
    if room < Space::SM {
        return true;
    }
    let mut job = egui::text::LayoutJob::simple_singleline(item.name.clone(), Type::Caption.font(), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
    let galley = painter.layout_job(job);
    let cut = galley.elided;
    painter.galley(pos2(left, mid - galley.size().y / 2.0), galley, color);
    cut
}

/// The widest a chip may be so `widths` fit in `room`: every chip keeps its
/// natural width when they fit; otherwise the widest shrink first, down to
/// `min`, and the narrow ones stay whole.
fn width_cap(widths: &[f32], room: f32, min: f32) -> f32 {
    if widths.iter().sum::<f32>() <= room {
        return f32::INFINITY;
    }
    let mut sorted = widths.to_vec();
    sorted.sort_by(f32::total_cmp);
    let mut used = 0.0;
    for (i, w) in sorted.iter().enumerate() {
        let rest = (sorted.len() - i) as f32;
        let cap = (room - used) / rest;
        if cap <= *w {
            return cap.max(min);
        }
        used += w;
    }
    min
}

/// The bar as it will look: the shown items on their sides, each a drag
/// source.
fn preview(
    ui: &mut Ui,
    theme: &Theme,
    layout: &Layout,
    defaults: &Arrangement,
    items: &[Item],
    dragged: Option<&str>,
) -> Bar {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), BAR_HEIGHT), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect_filled(rect, Radius::SM, theme.background);
    painter.rect_stroke(rect, Radius::SM, Stroke::new(1.0, theme.border), egui::StrokeKind::Inside);
    let arrangement = layout.arrange(defaults);
    let find = |key: &String| items.iter().find(|item| &item.key == key).filter(|_| !layout.is_hidden(key));
    let mid = rect.center().y;
    let left_items: Vec<&Item> = arrangement.left.iter().filter_map(find).collect();
    let right_items: Vec<&Item> = arrangement.right.iter().filter_map(find).collect();
    let natural: Vec<f32> = left_items.iter().chain(&right_items).map(|item| chip_width(ui, item)).collect();
    let gaps = (left_items.len().saturating_sub(1) + right_items.len().saturating_sub(1)) as f32 * CHIP_GAP;
    let room = rect.width() - 2.0 * EDGE - gaps - MIDDLE_GAP;
    let cap = width_cap(&natural, room, MIN_CHIP);
    let fit = |item: &Item| chip_width(ui, item).min(cap);
    let mut chips = Vec::new();
    let mut x = rect.left() + EDGE;
    for item in left_items {
        let w = fit(item);
        chips.push(Chip {
            key: item.key.clone(),
            left: true,
            rect: Rect::from_min_size(pos2(x, mid - CHIP_HEIGHT / 2.0), vec2(w, CHIP_HEIGHT)),
        });
        x += w + CHIP_GAP;
    }
    let mut right = Vec::new();
    let mut x = rect.right() - EDGE;
    for item in right_items.into_iter().rev() {
        let w = fit(item);
        x -= w;
        right.push(Chip {
            key: item.key.clone(),
            left: false,
            rect: Rect::from_min_size(pos2(x, mid - CHIP_HEIGHT / 2.0), vec2(w, CHIP_HEIGHT)),
        });
        x -= CHIP_GAP;
    }
    right.reverse();
    chips.extend(right);
    if chips.is_empty() {
        let text = "Every item is hidden. Drag one here to show it.";
        painter.text(rect.center(), Align2::CENTER_CENTER, text, Type::Caption.font(), theme.text_tertiary);
    }
    for chip in &chips {
        let Some(item) = items.iter().find(|item| item.key == chip.key) else { continue };
        let id = ui.scope_id().with(("status-bar-chip", &chip.key));
        let response = ui.interact(chip.rect, id, Sense::drag());
        if response.dragged() || response.drag_started() {
            response.dnd_set_drag_payload(Dragged(chip.key.clone()));
        }
        let mut chip_painter = painter.clone();
        if dragged == Some(chip.key.as_str()) {
            chip_painter.set_opacity(0.3);
        }
        let fill = if response.hovered() && dragged.is_none() { theme.hover_fill } else { theme.subtle_fill };
        chip_painter.rect_filled(chip.rect, Radius::SM, fill);
        let cut = paint_chip(&chip_painter, chip.rect, item, theme.text_secondary);
        if dragged.is_none() {
            let response = response.on_hover_cursor(CursorIcon::Grab);
            if cut {
                response.on_hover_text(&item.name);
            }
        }
    }
    Bar { rect, chips }
}

/// Every item with its icon, name, description and switch; each row drags
/// onto the preview. Returns the list's rect.
fn item_list(
    ui: &mut Ui,
    theme: &Theme,
    layout: &Layout,
    items: &[Item],
    dragged: Option<&str>,
    next: &mut Option<Layout>,
) -> Rect {
    let top = ui.cursor().min;
    for item in items {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::drag());
        if response.dragged() || response.drag_started() {
            response.dnd_set_drag_payload(Dragged(item.key.clone()));
        }
        let painter = ui.painter();
        if response.hovered() && dragged.is_none() {
            painter.rect_filled(rect, Radius::SM, theme.hover_fill);
        }
        let shown = !layout.is_hidden(&item.key);
        let mid = rect.center().y;
        let mut x = rect.left() + Space::SM;
        let tint = if shown { theme.text_secondary } else { theme.text_tertiary };
        paint_icon(painter, pos2(x + IconSize::STANDARD / 2.0, mid), item.icon, IconSize::STANDARD, tint);
        x += IconSize::STANDARD + Space::MD;
        let name = if shown { theme.text } else { theme.text_secondary };
        painter.text(pos2(x, mid - 1.0), Align2::LEFT_BOTTOM, &item.name, Type::Body.font(), name);
        painter.text(
            pos2(x, mid + 1.0),
            Align2::LEFT_TOP,
            &item.description,
            Type::Caption.font(),
            theme.text_secondary,
        );
        let mut on = shown;
        let switch = Rect::from_center_size(pos2(rect.right() - Space::SM - 20.0, mid), vec2(40.0, 24.0));
        if ui.put(switch, Switch::new(&mut on).label(&item.name)).changed() {
            let mut toggled = layout.clone();
            toggled.set_hidden(&item.key, !on);
            *next = Some(toggled);
        }
        if dragged.is_none() {
            response.on_hover_cursor(CursorIcon::Grab);
        }
    }
    Rect::from_min_max(top, pos2(top.x + ui.available_width(), ui.cursor().min.y))
}

/// The dragged item under the pointer, as a chip.
fn ghost(ctx: &egui::Context, theme: &Theme, items: &[Item], key: &str, pointer: egui::Pos2) {
    let Some(item) = items.iter().find(|item| item.key == key) else { return };
    let painter =
        ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("boo.settings.status-bar.ghost")));
    let text = painter.layout_no_wrap(item.name.clone(), Type::Caption.font(), theme.text).size().x;
    let w = CHIP_PAD * 2.0 + IconSize::INLINE + Space::XS + text;
    let rect = Rect::from_min_size(pointer + vec2(-w / 2.0, -CHIP_HEIGHT / 2.0), vec2(w, CHIP_HEIGHT));
    let shadow = egui::epaint::Shadow {
        offset: [0, 2],
        blur: 10,
        spread: 0,
        color: ctx.global_style().visuals.popup_shadow.color,
    };
    painter.add(shadow.as_shape(rect, Radius::SM));
    painter.rect_filled(rect, Radius::SM, theme.raised);
    painter.rect_stroke(rect, Radius::SM, Stroke::new(1.0, theme.border), egui::StrokeKind::Inside);
    paint_chip(&painter, rect, item, theme.text);
}

/// The item list's description of a saved layout, for tests: the shown
/// keys per side.
#[cfg(test)]
fn shown(layout: &Layout, defaults: &Arrangement) -> (Vec<String>, Vec<String>) {
    let arrangement = layout.arrange(defaults);
    let keep = |ids: Vec<String>| ids.into_iter().filter(|id| !layout.is_hidden(id)).collect();
    (keep(arrangement.left), keep(arrangement.right))
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::serde_json::Value;
    use boo_plugin::RecordingHost;

    #[test]
    fn chips_shrink_widest_first_to_fit_the_bar() {
        assert_eq!(width_cap(&[40.0, 60.0], 200.0, 20.0), f32::INFINITY);
        // 40 stays whole; the two wide ones share the remaining 80.
        assert_eq!(width_cap(&[40.0, 100.0, 120.0], 120.0, 20.0), 40.0);
        assert_eq!(width_cap(&[30.0, 100.0, 120.0], 130.0, 20.0), 50.0);
        // Never below the icon.
        assert_eq!(width_cap(&[100.0, 100.0], 10.0, 20.0), 20.0);
    }

    #[test]
    fn the_catalog_falls_back_to_the_built_in_segments() {
        let host = RecordingHost::default();
        let (defaults, items) = catalog(&host);
        assert_eq!(defaults, status_layout::built_in_defaults());
        assert_eq!(items[0].name, "Connection");
        assert_eq!(items.iter().find(|i| i.key == "time").map(|i| i.icon), Some(Icon::Clock));
    }

    #[test]
    fn plugin_items_keep_distinct_names_and_their_icons() {
        let entry = |key: &str, name: &str, icon| StatusEntry { key: key.into(), name: name.into(), icon, left: false };
        let published = vec![
            entry("plugin/agents/agent", "Agent in This Tab", Some(Icon::Bot)),
            entry("plugin/agents/inbox", "Agent Inbox", Some(Icon::Circle)),
            entry("plugin/probe/0", "probe", None),
            entry("plugin/probe/1", "probe", None),
        ];
        let (defaults, items) = list(published, &[]);
        let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["Agent in This Tab", "Agent Inbox", "probe", "probe 2"]);
        assert_eq!(items[0].icon, Icon::Bot);
        assert_eq!(items[2].icon, Icon::Puzzle);
        assert!(items[1].description.contains("agents"));
        assert_eq!(defaults.right.len(), 4);
    }

    #[test]
    fn items_describe_where_they_come_from() {
        assert_eq!(describe("path"), "The pane's working directory.");
        assert!(describe("ipc/build").contains("script"));
        assert_eq!(icon("plugin/git-panel/0"), Icon::Puzzle);
    }

    #[test]
    fn the_editor_reads_and_writes_the_layout_setting() {
        let mut host = RecordingHost::default();
        assert_eq!(saved(&host), Layout::default());
        let layout = Layout { left: vec!["time".into()], hidden: vec!["path".into()], ..Layout::default() };
        host.set_app_setting(KEY, layout.to_value());
        assert_eq!(saved(&host), layout);
        host.set_app_setting(KEY, Value::from("junk"));
        assert_eq!(saved(&host), Layout::default());
    }

    #[test]
    fn dropping_a_hidden_item_on_the_preview_shows_it_in_place() {
        let defaults = status_layout::built_in_defaults();
        let mut layout = Layout { hidden: vec!["time".into()], ..Layout::default() };
        layout.drop_on_bar(&defaults, "time", true, Some("path"));
        let (left, right) = shown(&layout, &defaults);
        assert_eq!(left, ["environment", "time", "path", "process"]);
        assert_eq!(right, ["ports", "pane-info"]);
    }
}
