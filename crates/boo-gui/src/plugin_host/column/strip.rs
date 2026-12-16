use super::*;

impl PluginHost {
    /// The switcher in `strip` (a column of cells when `vertical`): a cell
    /// per tab, then, apart from them, a "…" for the ones that do not fit
    /// and the panels and islands the column can keep open, at its far end.
    /// Its background moves it; a right click places it, with
    /// `stacks` saying whether its column holds more (`None`: as drawn last
    /// frame).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_switcher(
        &mut self,
        ui: &mut egui::Ui,
        strip: Rect,
        core: &GuiCore,
        layout: &SidebarLayout,
        tabs: &[Tab],
        selected: &str,
        vertical: bool,
        stacks: Option<bool>,
        card: IslandStyle,
    ) {
        let ctx = ui.ctx().clone();
        let painter = ui.painter().clone();
        // Registered first, so the cells over it take their clicks.
        let background = ui.interact(strip, egui::Id::unique("boo.sidebar.switcher"), Sense::click());
        // A grip pops out beside the switcher while the pointer is over it,
        // and stays while it drags: it takes none of the cells' room. The
        // background moves the switcher too; either drags the grip along.
        // A sidebar switcher sits in a card [`Space::XS`] around it; the
        // toolbar's pill (`stacks` given) is its own card.
        let pad = if stacks.is_some() { 0.0 } else { Space::XS };
        let grip = grip_rect(strip, vertical, ctx.content_rect(), pad);
        let source = strip.union(grip);
        let mut look = SwitcherLook { pad, style: card, strip, grip, vertical, cells: Vec::new(), more: None };
        switcher_drag().arm(&with_rect(&background, source), ());
        crate::chrome::drag::grab_on_hover(&background);
        let moving = switcher_drag().dragged(&ctx).is_some() || switcher_drag().returning(&ctx);
        let reveal_id = switcher_reveal(&ctx);
        // Shown last frame: the pointer may then move onto it.
        let shown = ctx.data(|d| d.get_temp::<bool>(reveal_id)).unwrap_or(false);
        let pointer = ctx.pointer_hover_pos();
        let over = moving
            || (!column_drag(&ctx)
                && pointer.is_some_and(|p| {
                    // Near the grip only, not anywhere over the strip; once
                    // shown, over its hit area too.
                    ui.rect_contains_pointer(strip) && grip.expand(NEAR_GRIP).contains(p)
                        || shown && hit_area(grip, strip).contains(p)
                }));
        let reveal = ctx.animate_bool_with_time(
            reveal_id,
            over,
            boo_plugin::style::Motion::secs(&ctx, boo_plugin::style::Motion::HOVER),
        );
        ctx.data_mut(|d| d.insert_temp(reveal_id, reveal > 0.0));
        if reveal > 0.0 {
            self.grip(&ctx, grip, strip, reveal, moving, source);
        }
        if background.secondary_clicked() {
            // In the column or on its rail: whether it has more than the
            // switcher, as drawn last frame.
            let stacks = stacks
                .unwrap_or_else(|| column::published(&ctx).is_some_and(|c| c.placed.iter().any(|p| p.id != SWITCHER)));
            place_menu(layout, stacks).show(&ctx, switcher_menu());
        }

        let length = if vertical { strip.height() } else { strip.width() };
        let selected_index = tabs.iter().position(|t| t.0 == selected);
        // The last cell is kept for "…"; once tabs overflow, their own "…"
        // takes it, so they lay out in the whole length.
        let mut lay = switcher(length - TAB_CELL_MIN, tabs.len(), selected_index);
        if lay.overflow {
            lay = switcher(length, tabs.len(), selected_index);
        }
        let mut drawn: Vec<(usize, Rect)> = Vec::new();
        for (slot, &index) in lay.shown.iter().enumerate() {
            let (id, name, icon) = &tabs[index];
            let r = cell_at(strip, vertical, lay.cell, slot);
            let response = ui
                .interact(r, egui::Id::unique(("sidebar-tab", id)), Sense::click())
                .on_hover_text(Type::Body.rich(name));
            sidebar_strip::drag().arm(&response, id.clone());
            crate::chrome::drag::grab_on_hover(&response);
            sidebar_strip::context_menu(&ctx, &response, id, name);
            drawn.push((index, r));
            let active = id == selected;
            look.cells.push((r, *icon, active));
            paint_icon(&painter, r.center(), *icon, IconSize::STANDARD, self.cell_ink(active, response.hovered()));
            if response.clicked() && sidebar_strip::drag().dragged(&ctx).is_none() {
                self.selected = Some(id.clone());
            }
        }
        // "…": the tabs without a cell, and the panels and islands the
        // column can keep open that are not switcher tabs (a tab opens as
        // an island from its own context menu), in one native menu.
        let more = egui::Id::unique("boo.sidebar.more");
        let addable = self.addable(layout, tabs);
        let hidden = self.hidden(core);
        if lay.overflow || !addable.is_empty() || !hidden.is_empty() {
            // At the far end of the strip, whatever room the tabs leave.
            let cell = lay.cell.max(TAB_CELL_MIN);
            let r = if vertical {
                Rect::from_min_size(pos2(strip.left(), strip.bottom() - cell), vec2(strip.width(), cell))
            } else {
                Rect::from_min_size(pos2(strip.right() - cell, strip.top()), vec2(cell, strip.height()))
            };
            look.more = Some((r, !drawn.is_empty()));
            if !drawn.is_empty() {
                self.more_divider(&painter, r, vertical);
            }
            let tip = if lay.overflow || addable.is_empty() { "More Panels" } else { "Add Island" };
            if self.strip_button(ui, r, more, Icon::Ellipsis, tip).clicked() {
                let mut menu = ActionMenu::new();
                for (index, (id, name, icon)) in tabs.iter().enumerate() {
                    if !lay.shown.contains(&index) {
                        menu.add(MenuItem::new("", name.clone()).icon(*icon), More::Show(id.clone()));
                    }
                }
                if lay.overflow && !addable.is_empty() {
                    menu.separator();
                    menu.submenu("Add Island", |menu| {
                        for (id, name, icon) in addable {
                            menu.add(MenuItem::new("", name).icon(icon), More::Add(id));
                        }
                    });
                } else {
                    for (id, name, icon) in addable {
                        menu.add(MenuItem::new("", name).icon(icon), More::Add(id));
                    }
                }
                if !hidden.is_empty() {
                    menu.separator();
                    menu.submenu("Show in Switcher", |menu| {
                        for (id, name, icon) in hidden {
                            menu.add(MenuItem::new("", name).icon(icon), More::Unhide(id));
                        }
                    });
                }
                menu.show(&ctx, more);
            }
        }
        match ActionMenu::<More>::take(&ctx, more) {
            Some(More::Show(id)) => self.selected = Some(id),
            Some(More::Add(id)) => self.edit_layout(core, |l| {
                l.insert(&id, None);
            }),
            Some(More::Unhide(id)) => {
                core.write_settings(|s| s.set_sidebar_panel_hidden(&id, false));
                self.selected = Some(id);
            }
            None => {}
        }

        ctx.data_mut(|d| d.insert_temp(switcher_ghost(), look));
        let order: Vec<String> = tabs.iter().map(|t| t.0.clone()).collect();
        self.targets.strip = Some(StripTarget {
            pass: ctx.cumulative_pass_nr(),
            rect: strip,
            vertical,
            cells: drawn.clone(),
            order: order.clone(),
        });
        let foreground = self.theme.foreground;
        let dropped = sidebar_strip::finish(
            &ctx,
            core,
            strip,
            vertical,
            &order,
            &drawn,
            self.theme.accent,
            |p, r, id| {
                if let Some((_, _, icon)) = tabs.iter().find(|t| t.0 == id) {
                    paint_icon(p, r.center(), *icon, IconSize::STANDARD, foreground);
                }
            },
            |pointer, id| {
                // Out of the strip a panel shows as the small window it
                // opens as, its header under the pointer.
                if self.is_builtin(id) {
                    return false;
                }
                let grab = vec2(PREVIEW.x / 2.0, HEADER / 2.0);
                self.paint_island_ghost(&ctx, Rect::from_min_size(pointer - grab, PREVIEW), id);
                true
            },
        );
        if let Some((id, pointer)) = dropped {
            self.drop_tab(&ctx, core, &id, pointer);
        }
        // From the first move the column and the panes show where it can go.
        if sidebar_strip::dragging(&ctx).is_some_and(|id| !self.is_builtin(&id)) {
            let pointer = ctx.pointer_latest_pos().filter(|p| !strip.expand(Space::SM).contains(*p));
            self.paint_drop_hints(&ctx, column::published(&ctx).map(|c| c.rect), pointer);
        }
        if let Some(id) = sidebar_strip::take_choice(&ctx, core) {
            self.open_island(core, &id);
        }
        self.finish_switcher_drag(&ctx, core);
        match ActionMenu::<SwitcherChoice>::take(&ctx, switcher_menu()) {
            Some(SwitcherChoice::Place(place, slot)) => self.edit_layout(core, |l| l.place_switcher(place, slot)),
            Some(SwitcherChoice::Save { global }) => {
                let reply = core.control("save_layout", json!({ "global": global }));
                match reply.str("error") {
                    Some(error) => {
                        self.toast_kind(&format!("Could not save the layout: {error}"), boo_plugin::ToastKind::Error)
                    }
                    None if global => {
                        self.toast_kind("New workspaces open with this layout", boo_plugin::ToastKind::Success)
                    }
                    None => self.toast_kind(
                        "New workspaces in this folder open with this layout",
                        boo_plugin::ToastKind::Success,
                    ),
                }
                self.requests.refresh = true;
            }
            Some(SwitcherChoice::Revert) => {
                core.control("revert_layout", json!({}));
                self.toast("Reverted the sidebar layout");
                self.requests.refresh = true;
            }
            None => {}
        }
    }

    /// An icon button cell of the switcher.
    fn strip_button(&self, ui: &mut egui::Ui, r: Rect, id: egui::Id, icon: Icon, tip: &str) -> egui::Response {
        let response = ui.interact(r, id, Sense::click()).on_hover_text(Type::Body.rich(tip));
        paint_icon(ui.painter(), r.center(), icon, IconSize::STANDARD, self.cell_ink(false, response.hovered()));
        response
    }

    /// A switcher cell's icon colour; the cells draw no fill. The selected
    /// panel is in the accent, the rest dimmed until the pointer is on them.
    fn cell_ink(&self, active: bool, hovered: bool) -> egui::Color32 {
        if active {
            self.theme.accent
        } else if hovered {
            self.theme.foreground
        } else {
            self.theme.foreground.gamma_multiply(CELL_IDLE)
        }
    }

    /// The switcher's grip in `grip`, beside `strip`, `reveal` of the way
    /// out: it slides out of the strip's edge as it fades in. Pressing it
    /// drags the switcher, `source` with the grip, along.
    pub(super) fn grip(&self, ctx: &egui::Context, grip: Rect, strip: Rect, reveal: f32, moving: bool, source: Rect) {
        let inward = (strip.center() - grip.center()).normalized() * grip.size().min_elem() * 0.5;
        let offset = inward * (1.0 - reveal);
        // A near miss lands on the window background and moves the window:
        // the grip takes presses a little past its edges, except on the
        // side of the strip, whose plugins keep theirs. The bar slides out
        // from under the strip's edge: it never draws over the strip.
        let hit = hit_area(grip, strip);
        egui::Area::new(egui::Id::unique("boo.sidebar.switcher.grip"))
            .order(egui::Order::Foreground)
            .fixed_pos(hit.min)
            .show(ctx, |ui| {
                ui.multiply_opacity(reveal);
                let (_, response) = ui.allocate_exact_size(hit.size(), Sense::click());
                switcher_drag().arm(&with_rect(&response, source), ());
                let hot = moving || response.hovered();
                if hot {
                    ctx.set_cursor_icon(if moving { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
                }
                // The sidebar head's bar, bare and muted. While the switcher
                // drags, its ghost carries the bar: none stays behind.
                if !moving {
                    let painter = ui.painter().with_clip_rect(hit);
                    grip_bar(&painter, grip, strip, offset, false, self.theme.muted);
                }
            });
    }

    /// A switcher icon let go off the switcher: in the column its plugin
    /// stays open there, elsewhere it opens as a pane tab.
    fn drop_tab(&mut self, ctx: &egui::Context, core: &GuiCore, id: &str, pointer: Pos2) {
        if self.is_builtin(id) {
            return;
        }
        match column::drop_slot(ctx, pointer) {
            Some(slot) => self.edit_layout(core, |l| {
                l.insert(id, Some(slot));
            }),
            None => {
                self.open_at(ctx, core, id, pointer);
            }
        }
    }

    /// Opens `id` where [`panel_drop`] lands a drop at `pointer` among the
    /// panes. False (nothing opens) when the pointer is not over them.
    pub(super) fn open_at(&mut self, ctx: &egui::Context, core: &GuiCore, id: &str, pointer: Pos2) -> bool {
        let Some(landing) = panel_drop::published(ctx).and_then(|panes| panes.landing(pointer)) else {
            return false;
        };
        // A card of the panel pane takes no side; a split names its side.
        let mut message = json!({ "panel": id, "pane_id": landing.pane.to_string() });
        if let Some(edge) = landing.edge {
            message["direction"] = json!(edge.name());
        }
        core.control("open_panel", message);
        // A panel shows in one place: its island leaves the column.
        self.edit_layout(core, |layout| layout.retain_islands(|island| island != id));
        true
    }

    /// While a plugin drags: every place it can go, outlined, and the one
    /// under `pointer` marked (none while it is over the strip). `col` is
    /// the column.
    pub(super) fn paint_drop_hints(&self, ctx: &egui::Context, col: Option<Rect>, pointer: Option<Pos2>) {
        let painter = drop_painter(ctx);
        let accent = self.theme.accent;
        let faint = Stroke::new(1.0, accent.gamma_multiply(0.45));
        let hot = Stroke::new(2.0, accent);
        let inside = egui::StrokeKind::Inside;
        if let Some(col) = col {
            painter.rect_stroke(col, Radius::ISLAND, faint, inside);
            let over = pointer.filter(|p| col.contains(*p));
            if let (Some(column), Some(pointer)) = (column::published(ctx).filter(|c| c.rect == col), over) {
                let slot = column::slot_at(&column.placed, pointer.y, column.stack_len);
                if let Some(y) = column::slot_y(&column.placed, slot, Metrics::default().gap) {
                    painter.hline(col.x_range().shrink(Space::SM), y, hot);
                }
            }
        }
        let Some(panes) = panel_drop::published(ctx) else { return };
        for (_, pane) in &panes.panes {
            painter.rect_stroke(*pane, Radius::ISLAND, faint, inside);
        }
        if let Some(landing) = pointer.and_then(|p| panes.landing(p)) {
            let preview = landing.preview.shrink(Space::XS);
            painter.rect_filled(preview, Radius::ISLAND, accent.gamma_multiply(0.12));
            painter.rect_stroke(preview, Radius::ISLAND, hot, inside);
        }
    }

    /// Where the switcher would go if let go at `pointer`.
    fn switcher_target(&self, ctx: &egui::Context, pointer: Pos2) -> Option<(SwitcherPlace, Option<usize>)> {
        let target = column::published(ctx)?;
        let zones = column::SwitcherZones::new(target.rect, &target.placed, SWITCHER_CARD, toolbar_lead(ctx));
        column::switcher_drop(&zones, &target.placed, target.stack_len, pointer)
    }

    /// Advances the drag of the switcher itself: the target marked while it
    /// drags, the layout changed on a drop.
    fn finish_switcher_drag(&mut self, ctx: &egui::Context, core: &GuiCore) {
        // The look is read only while a ghost is drawn.
        let ghost = |ghost: Rect| {
            if let Some(look) = ctx.data(|d| d.get_temp::<SwitcherLook>(switcher_ghost())) {
                self.paint_switcher_ghost(ctx, &look, ghost);
            }
        };
        match switcher_drag().update(ctx) {
            Step::Idle => {}
            Step::Dragging { pointer, ghost: at, .. } => {
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                self.paint_switcher_target(ctx, self.switcher_target(ctx, pointer));
                ghost(at);
                ctx.request_repaint();
            }
            Step::Returning { ghost: at, .. } => {
                ghost(at);
                ctx.request_repaint();
            }
            Step::Dropped { pointer, .. } => {
                if let Some((place, slot)) = self.switcher_target(ctx, pointer) {
                    self.edit_layout(core, |l| l.place_switcher(place, slot));
                }
            }
        }
    }

    /// The hairline that sets "…" (`r`) apart from the tabs before it.
    fn more_divider(&self, painter: &egui::Painter, r: Rect, vertical: bool) {
        let stroke = Stroke::new(1.0, self.theme.separator);
        if vertical {
            painter.hline(r.x_range().shrink(Space::SM), r.top(), stroke);
        } else {
            painter.vline(r.left(), r.y_range().shrink(Space::SM), stroke);
        }
    }

    /// The switcher's ghost at `ghost` (where the cells and grip moved to):
    /// its card, cells and grip as the sidebar draws them, so what lifts off
    /// is the switcher itself.
    fn paint_switcher_ghost(&self, ctx: &egui::Context, look: &SwitcherLook, ghost: Rect) {
        // The drag moves the cells and grip together.
        let to = ghost.min - look.strip.union(look.grip).min;
        let card = look.card().translate(to);
        let radius = look.style.radius;
        paint_ghost(ctx, "sidebar-switcher", card, radius, |painter| {
            // The card may be translucent over the window: an opaque base
            // keeps what it passes over from showing through.
            painter.rect_filled(card, radius, self.theme.surface);
            paint_island(painter, card, &look.style);
            for &(cell, icon, active) in &look.cells {
                paint_icon(
                    painter,
                    cell.translate(to).center(),
                    icon,
                    IconSize::STANDARD,
                    self.cell_ink(active, false),
                );
            }
            if let Some((more, after_tabs)) = look.more {
                let more = more.translate(to);
                if after_tabs {
                    self.more_divider(painter, more, look.vertical);
                }
                paint_icon(painter, more.center(), Icon::Ellipsis, IconSize::STANDARD, self.cell_ink(false, false));
            }
            grip_bar(painter, look.grip.translate(to), look.strip.translate(to), Vec2::ZERO, true, self.theme.accent);
        });
    }

    /// Marks every place a dragged switcher can go as a faint band: the
    /// toolbar above the sidebar, both sides, the column's top and bottom.
    /// The one it would land in (`target`) shows strong, with its name.
    fn paint_switcher_target(&self, ctx: &egui::Context, target: Option<(SwitcherPlace, Option<usize>)>) {
        let Some(column) = column::published(ctx) else { return };
        let painter = drop_painter(ctx);
        let accent = self.theme.accent;
        let zones = column::SwitcherZones::new(column.rect, &column.placed, SWITCHER_CARD, toolbar_lead(ctx));
        let others: Vec<_> = column.placed.iter().filter(|p| p.id != SWITCHER).collect();
        let first = others.first().map_or(0, |p| p.index);
        // Each zone a faint band; the one it would land in strong, named.
        let zone = |r: Rect, hot: bool, name: &str| {
            let r = r.shrink(Space::XXS);
            let fill = accent.gamma_multiply(if hot { 0.22 } else { 0.06 });
            let stroke = Stroke::new(if hot { 1.5 } else { 1.0 }, accent.gamma_multiply(if hot { 0.9 } else { 0.3 }));
            painter.rect(r, Radius::CONTROL, fill, stroke, egui::StrokeKind::Inside);
            if !hot {
                return;
            }
            if r.width() > r.height() {
                painter.text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    name,
                    Type::Caption.font(),
                    self.theme.foreground,
                );
                return;
            }
            // A rail band is too narrow for its name: a tag beside it, inside the column.
            let galley = painter.layout_no_wrap(name.to_owned(), Type::Caption.font(), self.theme.foreground);
            let size = galley.size() + vec2(Space::SM, Space::XS) * 2.0;
            let x = if r.center().x < column.rect.center().x {
                r.right() + Space::XS
            } else {
                r.left() - Space::XS - size.x
            };
            let tag = Rect::from_min_size(pos2(x, r.center().y - size.y / 2.0), size);
            painter.rect(tag, Radius::CONTROL, self.theme.surface, Stroke::new(1.0, accent), egui::StrokeKind::Inside);
            painter.galley(tag.center() - galley.size() / 2.0, galley, self.theme.foreground);
        };
        let (place, slot) = target.unwrap_or((SwitcherPlace::Stack, None));
        let hot = |p: SwitcherPlace| target.is_some() && place == p;
        zone(zones.toolbar, hot(SwitcherPlace::Toolbar), "Toolbar");
        zone(zones.left, hot(SwitcherPlace::Left), "Left");
        zone(zones.right, hot(SwitcherPlace::Right), "Right");
        let stacked = |s: usize| hot(SwitcherPlace::Stack) && slot == Some(s);
        if let Some(top) = zones.top {
            zone(top, stacked(first), "Top");
        }
        if let Some(bottom) = zones.bottom {
            zone(bottom, stacked(column.stack_len), "Bottom");
        }
        // Between two islands: a line in the gap.
        if let Some(s) = slot.filter(|s| hot(SwitcherPlace::Stack) && *s != first && *s != column.stack_len) {
            if let Some(y) = column::slot_y(&column.placed, s, Metrics::default().gap) {
                let x = zones.left.right()..=zones.right.left();
                painter.hline(egui::Rangef::from(x).shrink(Space::SM), y, Stroke::new(2.0, accent));
            }
        }
    }
}

/// A choice in the switcher's "…" menu.
#[derive(Clone)]
enum More {
    /// Shows a tab that has no cell.
    Show(String),
    /// Keeps a panel or island open in the column.
    Add(String),
    /// Puts a hidden panel back in the switcher.
    Unhide(String),
}

/// The switcher as drawn this frame, for its ghost.
#[derive(Clone)]
struct SwitcherLook {
    /// The card's margin around `strip`, and how the sidebar paints it.
    pad: f32,
    style: IslandStyle,
    /// The cells' band inside the card, and the grip beside it.
    strip: Rect,
    grip: Rect,
    vertical: bool,
    /// Each shown cell: its rect, icon, and whether its tab is selected.
    cells: Vec<(Rect, Icon, bool)>,
    /// "…" at the far end, and whether a hairline sets it apart from tabs.
    more: Option<(Rect, bool)>,
}

impl SwitcherLook {
    /// The card around the cells.
    fn card(&self) -> Rect {
        self.strip.expand(self.pad)
    }
}
