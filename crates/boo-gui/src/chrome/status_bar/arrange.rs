use super::*;

/// The segments in the order the bar draws them, and the default order of
/// everything the bar can show. The default is the built-in order (by
/// `order`; the right side reversed so the lowest order sits nearest the
/// right edge, as in Swift); built-in segments and the `known` items not
/// shown now keep their slot in it, so it does not change with what shows.
/// The saved layout reorders it and hides segments. Left chips run left to
/// right, right chips left to right up to the edge.
pub(super) fn arranged(
    segments: Vec<Segment>,
    known: &[(StatusEntry, i32)],
    layout: &Layout,
) -> (Arrangement, Vec<Segment>) {
    let mut slots: Vec<(String, StatusSide, i32)> = segments.iter().map(|s| (s.key.clone(), s.side, s.order)).collect();
    for (entry, order) in known {
        if !slots.iter().any(|(key, ..)| *key == entry.key) {
            let side = if entry.left { StatusSide::Left } else { StatusSide::Right };
            slots.push((entry.key.clone(), side, *order));
        }
    }
    for built_in in status_layout::BUILT_IN {
        if !slots.iter().any(|(key, ..)| key == built_in.id) {
            let side = if built_in.left { StatusSide::Left } else { StatusSide::Right };
            slots.push((built_in.id.to_string(), side, built_in_order(built_in.id)));
        }
    }
    let side = |side: StatusSide| {
        let mut list: Vec<&(String, StatusSide, i32)> = slots.iter().filter(|s| s.1 == side).collect();
        list.sort_by_key(|s| s.2);
        list.into_iter().map(|s| s.0.clone()).collect::<Vec<String>>()
    };
    let mut right = side(StatusSide::Right);
    right.reverse();
    let defaults = Arrangement { left: side(StatusSide::Left), right };
    let arrangement = layout.arrange(&defaults);
    let mut by_key: std::collections::HashMap<String, Segment> =
        segments.into_iter().map(|s| (s.key.clone(), s)).collect();
    let mut out = Vec::new();
    for (ids, side) in [(arrangement.left, StatusSide::Left), (arrangement.right, StatusSide::Right)] {
        for id in ids.iter().filter(|id| !layout.is_hidden(id)) {
            if let Some(mut segment) = by_key.remove(id) {
                segment.side = side;
                out.push(segment);
            }
        }
    }
    (defaults, out)
}

/// Where a built-in segment sorts among plugin items.
fn built_in_order(id: &str) -> i32 {
    match id {
        "environment" => ENVIRONMENT_ORDER,
        "path" => PATH_ORDER,
        "process" => PROCESS_ORDER,
        "time" => TIME_ORDER,
        "pane-info" => PANE_INFO_ORDER,
        "ports" => PORTS_ORDER,
        _ => 0,
    }
}

/// A segment's name in the menu and in Settings.
fn display_name(id: &str, names: &std::collections::HashMap<String, String>) -> String {
    status_layout::built_in(id)
        .map(|b| b.name.to_string())
        .or_else(|| names.get(id).cloned())
        .unwrap_or_else(|| id.to_string())
}

/// Every segment in `defaults`, left side first, named and with the icon
/// of its `known` entry, for [`boo_plugin::Host::status_items`].
pub(super) fn catalog(defaults: &Arrangement, known: &[(StatusEntry, i32)]) -> Vec<StatusEntry> {
    let names = names(known);
    let side = |ids: &[String], left: bool| {
        ids.iter()
            .map(|id| StatusEntry {
                key: id.clone(),
                name: display_name(id, &names),
                icon: known.iter().find(|(entry, _)| entry.key == *id).and_then(|(entry, _)| entry.icon),
                left,
            })
            .collect::<Vec<_>>()
    };
    let mut items = side(&defaults.left, true);
    items.extend(side(&defaults.right, false));
    items
}

/// The names of the `known` items by key.
pub(super) fn names(known: &[(StatusEntry, i32)]) -> std::collections::HashMap<String, String> {
    known.iter().map(|(entry, _)| (entry.key.clone(), entry.name.clone())).collect()
}

/// The right-click menu: every segment in the user's order, checked when it
/// shows, then the way to Settings.
pub(super) fn bar_menu(
    arrangement: &Arrangement,
    layout: &Layout,
    names: &std::collections::HashMap<String, String>,
) -> ActionMenu<BarAction> {
    let mut menu = ActionMenu::new();
    for id in arrangement.left.iter().chain(&arrangement.right) {
        let item = MenuItem::new("", display_name(id, names)).checked(!layout.is_hidden(id));
        menu.add(item, BarAction::Toggle(id.clone()));
    }
    menu.separator();
    menu.add(MenuItem::new("", "Customize Status Bar…").icon(Icon::SlidersHorizontal), BarAction::Customize);
    menu
}

pub(super) fn bar_action(action: BarAction, layout: &Layout, cx: &Cx, ctx: &egui::Context, plugins: &mut PluginHost) {
    match action {
        BarAction::Toggle(id) => {
            let mut layout = layout.clone();
            layout.toggle(&id);
            cx.core.write_settings(|s| s.set_status_bar_layout(&layout));
        }
        BarAction::Customize => plugins.open_window_at("settings", "status-bar", cx.core, ctx),
    }
}

/// A chip as drawn this frame, with the text it shows.
pub(super) struct Drawn<'a> {
    pub(super) segment: &'a Segment,
    pub(super) text: &'a str,
    pub(super) rect: egui::Rect,
}

/// Paints a chip's icon and text in `chip`.
pub(super) fn paint_chip(painter: &egui::Painter, chip: egui::Rect, segment: &Segment, text: &str, color: Color32) {
    let mid = chip.center().y;
    let mut x = chip.left() + CHIP_PAD;
    if let Some(icon) = segment.icon {
        paint_icon(painter, pos2(x + IconSize::INLINE / 2.0, mid), icon, IconSize::INLINE, color);
        x += IconSize::INLINE + Space::XS;
    }
    if !text.is_empty() {
        let galley = painter.layout_no_wrap(text.to_string(), Type::Caption.font(), color);
        let top = crate::chrome::text::cap_top(&galley, Type::Caption.size(), mid);
        painter.with_clip_rect(chip).galley(pos2(x, top), galley, color);
    }
}

/// Advances the chip drag after the chips drew: the marker and the ghost
/// while it drags, the new layout saved on a drop over the bar.
pub(super) fn finish_drag(
    ctx: &egui::Context,
    bar: egui::Rect,
    drawn: &[Drawn],
    layout: &Layout,
    defaults: &Arrangement,
    theme: &Theme,
    cx: &Cx,
) {
    let mut cells: Vec<status_layout::Cell> = drawn
        .iter()
        .map(|d| status_layout::Cell {
            key: &d.segment.key,
            left: d.segment.side == StatusSide::Left,
            min: d.rect.left(),
            max: d.rect.right(),
        })
        .collect();
    cells.sort_by(|a, b| a.min.total_cmp(&b.min));
    let inner = (bar.left() + EDGE, bar.right() - EDGE);
    let over = |pointer: egui::Pos2| bar.expand2(vec2(0.0, bar.height())).contains(pointer);
    let ghost = |ghost: egui::Rect, key: &str| {
        let Some(chip) = drawn.iter().find(|d| d.segment.key == key) else { return };
        paint_ghost(ctx, "status-bar", ghost, Radius::SM, |painter| {
            painter.rect_filled(ghost, Radius::SM, theme.raised);
            paint_chip(painter, ghost, chip.segment, chip.text, chip.segment.color);
        });
    };
    match drag().update(ctx) {
        Step::Idle => {}
        Step::Dragging { payload, pointer, ghost: at } => {
            ctx.set_cursor_icon(CursorIcon::Grabbing);
            if over(pointer) {
                let target = status_layout::drop_slot(&cells, inner, pointer.x);
                if status_layout::slot_moves(&cells, &payload, &target) {
                    let painter = ctx.layer_painter(egui::LayerId::new(
                        egui::Order::Foreground,
                        egui::Id::unique("boo.status-bar.drop"),
                    ));
                    let y = egui::Rangef::new(bar.center().y - CHIP_HEIGHT / 2.0, bar.center().y + CHIP_HEIGHT / 2.0);
                    painter.vline(target.marker, y, Stroke::new(2.0, theme.accent));
                }
            }
            ghost(at, &payload);
        }
        Step::Returning { payload, ghost: at } => ghost(at, &payload),
        Step::Dropped { payload, pointer } => {
            if over(pointer) {
                let target = status_layout::drop_slot(&cells, inner, pointer.x);
                if status_layout::slot_moves(&cells, &payload, &target) {
                    let mut layout = layout.clone();
                    layout.drop_on_bar(defaults, &payload, target.left, target.before.as_deref());
                    cx.core.write_settings(|s| s.set_status_bar_layout(&layout));
                }
            }
        }
    }
}
