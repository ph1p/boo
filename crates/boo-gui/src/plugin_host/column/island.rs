use super::*;

impl PluginHost {
    /// One island of the column or the `aside`: a header (title, close)
    /// that drags and has a menu, then the island's body. True when it
    /// asked for a refresh.
    pub(super) fn draw_island(&mut self, ui: &mut egui::Ui, rect: Rect, core: &GuiCore, id: &str, aside: bool) -> bool {
        let ctx = ui.ctx().clone();
        let Some((name, _)) = self.island_label(id) else { return false };
        let head = self.island_head(ui, rect, ("sidebar-island", id), &name, Some("Close Island"));
        crate::chrome::drag::grab_on_hover(&head.response);
        island_drag().arm_preview(&head.response, id.to_string(), PREVIEW);
        if head.response.secondary_clicked() {
            let mut menu = ActionMenu::new();
            menu.add(MenuItem::new("", "Open as Tab").icon(Icon::Columns2), IslandChoice::Tab(id.to_string()));
            if aside {
                let pin = IslandChoice::Pin(id.to_string());
                menu.add(MenuItem::new("", "Move to Sidebar").icon(Icon::Pin), pin);
            }
            if !id.contains('/') {
                let back = IslandChoice::Tuck(id.to_string());
                menu.add(MenuItem::new("", "Back to Sidebar").icon(Icon::PanelLeft), back);
            }
            menu.add(MenuItem::new("", "Close Island").icon(Icon::X), IslandChoice::Close(id.to_string()));
            menu.show(&ctx, island_menu());
        }
        if head.closed {
            self.edit_layout(core, |l| {
                l.remove(id);
            });
        }
        self.island_body(ui, head, core, id, None)
    }

    /// A panel pane's card for the panel tab `tab`: an island like the
    /// sidebar's, its header the tab's drag handle. Closing it closes the
    /// tab. Returns the header's response and whether the panel asks for
    /// a refresh.
    pub fn draw_panel_card(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        core: &GuiCore,
        panel: &str,
        tab: boo_core::Id,
    ) -> (egui::Response, bool) {
        let name = self.island_label(panel).map_or_else(|| panel.to_string(), |(name, _)| name);
        let head = self.island_head(ui, rect, ("panel-card", tab), &name, Some("Close Panel"));
        let response = head.response.clone();
        if head.closed {
            core.close_tab(tab);
            return (response, true);
        }
        let refresh = self.island_body(ui, head, core, panel, Some(tab));
        (response, refresh)
    }

    /// The selected panel on the column's main card, under an island's
    /// header so it looks the same docked as undocked; no close, for the
    /// switcher picks it. The header drags it out of the switcher, as an
    /// island's does; a right click keeps it open or opens it as a tab.
    pub(super) fn draw_main(&mut self, ui: &mut egui::Ui, rect: Rect, core: &GuiCore, id: &str) -> bool {
        let ctx = ui.ctx().clone();
        let name = self.island_label(id).map(|(name, _)| name).unwrap_or_else(|| id.to_string());
        let head = self.island_head(ui, rect, ("sidebar-main", id), &name, None);
        crate::chrome::drag::grab_on_hover(&head.response);
        island_drag().arm_preview(&head.response, id.to_string(), PREVIEW);
        if head.response.secondary_clicked() {
            let mut menu = ActionMenu::new();
            menu.add(MenuItem::new("", "Keep Open as Island").icon(Icon::Pin), IslandChoice::Pin(id.to_string()));
            menu.add(MenuItem::new("", "Open as Tab").icon(Icon::Columns2), IslandChoice::Tab(id.to_string()));
            menu.show(&ctx, island_menu());
        }
        self.island_body(ui, head, core, id, None)
    }

    /// The workspace list's header in `rect`, in the column or in a pane:
    /// an island's, without a close button, for the list never closes.
    pub fn workspaces_head(
        &self,
        ui: &mut egui::Ui,
        rect: Rect,
        salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    ) -> (egui::Response, WorkspacesCard) {
        let head = self.island_head(ui, rect, ("workspaces", salt), "Workspaces", None);
        let card = WorkspacesCard { head: head.response.rect, row: head.row, body: head.body };
        (head.response, card)
    }

    /// An island's header in `rect`: title and close button over a
    /// hairline. The space between title and close is the plugin's
    /// header row ([`header_offer_row`]).
    fn island_head(
        &self,
        ui: &mut egui::Ui,
        rect: Rect,
        salt: impl std::hash::Hash + std::fmt::Debug + Copy,
        name: &str,
        close_tip: Option<&str>,
    ) -> IslandHead {
        let head = Rect::from_min_size(rect.min, vec2(rect.width(), HEADER.min(rect.height())));
        let painter = ui.painter_at(rect);
        let response = ui.interact(head, egui::Id::unique(("island-head", salt)), Sense::click());
        let size = 20.0;
        let close =
            Rect::from_center_size(pos2(head.right() - Space::SM - size / 2.0, head.center().y), vec2(size, size));
        // Without a tip, no close button: its room goes to the row.
        let close = if close_tip.is_some() {
            close
        } else {
            Rect::from_x_y_ranges(close.right()..=close.right(), close.y_range())
        };
        let closer = close_tip.map(|tip| {
            let closer = ui
                .interact(close, egui::Id::unique(("island-close", salt)), Sense::click())
                .on_hover_text(Type::Body.rich(tip));
            if closer.hovered() {
                painter.rect_filled(close, Radius::CONTROL, self.theme.hover_fill);
            }
            let close_color = if closer.hovered() { self.theme.text } else { self.theme.text_tertiary };
            paint_icon(&painter, close.center(), Icon::X, IconSize::INLINE, close_color);
            closer
        });
        let title_x = head.left() + Space::MD;
        let title_clip = Rect::from_x_y_ranges(title_x..=close.left() - Space::XS, head.y_range());
        let title = painter.with_clip_rect(title_clip).text(
            pos2(title_x, head.center().y),
            Align2::LEFT_CENTER,
            name,
            Type::Body.font(),
            self.theme.text,
        );
        painter.hline(rect.x_range(), head.bottom() - 0.5, Stroke::new(1.0, self.theme.separator));
        let row_left = (title.right() + Space::SM).min(close.left());
        // Without a close button the row runs to the list's own inset, so a
        // "+" at its end lines up with the rows' hover below.
        let end = if closer.is_some() { close.left() - Space::XXS } else { close.left() };
        let row = Rect::from_x_y_ranges(row_left.min(end)..=end, head.y_range());
        let body = Rect::from_min_max(pos2(rect.left(), head.bottom()), rect.max);
        IslandHead { response, closed: closer.is_some_and(|c| c.clicked()), row, body }
    }

    /// The panel `id` under its island header; the panel's own header
    /// moves into the island's (no second title).
    fn island_body(
        &mut self,
        ui: &mut egui::Ui,
        head: IslandHead,
        core: &GuiCore,
        id: &str,
        tab: Option<boo_core::Id>,
    ) -> bool {
        if head.body.height() <= 0.0 {
            return false;
        }
        let ctx = ui.ctx().clone();
        header_offer_row(&ctx, Some(head.row));
        let refresh = self.draw_panel(ui, head.body, core, id, tab, crate::plugin_host::PANEL_TOP);
        header_offer_row(&ctx, None);
        refresh
    }

    /// The gaps between the column's entries resize the island beside
    /// them; the height saves when the drag ends.
    pub(super) fn resize_handles(&mut self, ui: &mut egui::Ui, core: &GuiCore, placed: &[Placed]) {
        for pair in placed.windows(2) {
            let (above, below) = (&pair[0], &pair[1]);
            let Some((target, grows_down)) = column::resized(&above.id, &below.id) else { continue };
            let band = Rect::from_x_y_ranges(above.rect.x_range(), above.rect.bottom() - 2.0..=below.rect.top() + 2.0);
            // Keyed by the gap: an island between two entries has a handle on
            // each side, both resizing it.
            let response = ui
                .interact(band, egui::Id::unique(("sidebar-resize", &above.id, &below.id)), Sense::drag())
                .on_hover_cursor(egui::CursorIcon::ResizeVertical);
            if response.drag_started() {
                let drawn = if grows_down { above.rect.height() } else { below.rect.height() };
                self.resize = Some((target.to_string(), f64::from(drawn)));
            }
            if response.dragged() {
                let dy = response.drag_delta().y;
                if let Some((_, height)) = self.resize.as_mut().filter(|(id, _)| id == target) {
                    *height = (*height + f64::from(if grows_down { dy } else { -dy })).max(MIN_HEIGHT);
                }
            }
            if response.drag_stopped() {
                if let Some((id, height)) = self.resize.take() {
                    self.edit_layout(core, |l| l.set_height(&id, height));
                }
            }
            if response.hovered() || response.dragged() {
                ui.painter().hline(
                    band.x_range().shrink(Space::LG),
                    band.center().y,
                    Stroke::new(2.0, self.theme.accent),
                );
            }
        }
    }

    /// Advances the drag of an island header, or of the main card's (the
    /// selected panel, in neither the stack nor the aside), once a frame:
    /// on the switcher, the main card or the sidebar's edge band it goes
    /// back among the switcher's tabs (on the switcher at the slot it was
    /// dropped on); in the column it moves, or the main panel stays open
    /// there as an island; on the aside or the band across from the
    /// sidebar it goes into the aside; elsewhere it opens as a pane tab.
    /// The main panel let go over its own card stays put. `col` and
    /// `placed` are the column as drawn, nothing while it is hidden.
    pub(super) fn finish_island_drag(
        &mut self,
        ctx: &egui::Context,
        core: &GuiCore,
        layout: &SidebarLayout,
        col: Rect,
        placed: &[Placed],
        gap: f32,
    ) {
        let pass = ctx.cumulative_pass_nr();
        if self.drag_pass.replace(pass) == Some(pass) {
            return;
        }
        let stack_len = layout.stack.len();
        let strip = self.targets.strip.clone().filter(|s| fresh(ctx, s.pass));
        let on_strip = |pointer: Pos2| strip.as_ref().filter(|s| s.rect.expand(Space::SM).contains(pointer));
        let accent = self.theme.accent;
        let main_card = placed.iter().find(|p| p.id == MAIN).map(|p| p.rect);
        // The main panel is the one dragged that the layout does not hold.
        let is_main = |payload: &str| !layout.contains(payload);
        let home = |payload: &str, pointer: Pos2| is_main(payload) && main_card.is_some_and(|r| r.contains(pointer));
        // Only a plugin's main panel has a tab to go back to.
        let tucks = |payload: &str| !payload.contains('/');
        let mover = |payload: &str| sidebar_edges::Mover { tucks: tucks(payload), main: !is_main(payload) };
        let tuck_at = |payload: &str, pointer: Pos2| sidebar_edges::target(ctx, mover(payload), pointer);
        match island_drag().update(ctx) {
            Step::Idle => {}
            Step::Dragging { payload, pointer, ghost } => {
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                let painter = drop_painter(ctx);
                if let Some(s) = on_strip(pointer) {
                    painter.rect_stroke(s.rect, Radius::CONTROL, Stroke::new(2.0, accent), egui::StrokeKind::Outside);
                } else if home(&payload, pointer) || tuck_at(&payload, pointer).is_some() {
                    // Its own card, the switcher or the aside (marked below).
                } else if col.contains(pointer) {
                    let slot = column::slot_at(placed, pointer.y, stack_len);
                    if let Some(y) = column::slot_y(placed, slot, gap) {
                        painter.hline(col.x_range().shrink(Space::SM), y, Stroke::new(2.0, accent));
                    }
                } else {
                    self.paint_drop_hints(ctx, None, Some(pointer));
                }
                sidebar_edges::paint(ctx, &self.theme, mover(&payload), Some(pointer));
                self.paint_island_ghost(ctx, ghost, &payload);
                ctx.request_repaint();
            }
            Step::Returning { payload, ghost } => {
                self.paint_island_ghost(ctx, ghost, &payload);
                ctx.request_repaint();
            }
            Step::Dropped { payload, pointer } => {
                if let Some(s) = on_strip(pointer) {
                    if tucks(&payload) {
                        let along = if s.vertical { pointer.y } else { pointer.x };
                        let before = sidebar_strip::insertion(&s.cells, along, s.vertical);
                        self.tuck(core, &payload, Some((&s.order, before)));
                    } else {
                        self.edit_layout(core, |l| {
                            l.remove(&payload);
                        });
                    }
                } else if home(&payload, pointer) {
                } else if let Some(tuck) = tuck_at(&payload, pointer) {
                    match tuck {
                        Tuck::Aside(slot) => {
                            self.place_aside(core, &payload, slot);
                        }
                        Tuck::Main | Tuck::Back => self.tuck(core, &payload, None),
                    }
                } else if col.contains(pointer) {
                    let slot = column::slot_at(placed, pointer.y, stack_len);
                    self.edit_layout(core, |l| {
                        l.insert(&payload, Some(slot));
                    });
                } else if self.open_at(ctx, core, &payload, pointer) {
                    self.edit_layout(core, |l| {
                        l.remove(&payload);
                    });
                }
            }
        }
    }

    /// Puts panel `id` back among the switcher's tabs, selected: out of the
    /// column, and in the tab order before index `before` of `order` when it
    /// was dropped on the switcher.
    pub fn tuck(&mut self, core: &GuiCore, id: &str, at: Option<(&[String], usize)>) {
        self.edit_layout(core, |l| {
            l.remove(id);
        });
        if let Some((order, before)) = at {
            let order = reordered(order, id, before);
            core.write_settings(|s| s.set_sidebar_tab_order(&order));
        }
        self.selected = Some(id.to_string());
    }

    fn paint_island_ghost(&self, ctx: &egui::Context, ghost: Rect, id: &str) {
        let Some((name, _)) = self.island_label(id) else { return };
        // A small island: its header with the name over an empty body.
        paint_ghost(ctx, "sidebar-island", ghost, Radius::ISLAND, |p| {
            p.rect_filled(ghost, Radius::ISLAND, self.theme.raised);
            let head = Rect::from_min_size(ghost.min, vec2(ghost.width(), HEADER.min(ghost.height())));
            let clip = head.shrink2(vec2(Space::MD, 0.0));
            p.with_clip_rect(clip).text(
                pos2(clip.left(), head.center().y),
                Align2::LEFT_CENTER,
                name,
                Type::Body.font(),
                self.theme.text,
            );
            if ghost.height() > head.height() {
                p.hline(ghost.x_range(), head.bottom() - 0.5, Stroke::new(1.0, self.theme.separator));
            }
        });
    }
}
