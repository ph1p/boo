use super::*;

impl PluginHost {
    /// Draws the sidebar column in `rect`: each entry of the workspace's
    /// [`SidebarLayout`] on a card in `style`, the switcher on a rail when
    /// it sits on a side. `builtin` are the app's own panels (id, name,
    /// icon); one selected is left to the app to draw.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_sidebar(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        core: &GuiCore,
        ws: &Workspace,
        builtin: &[(&'static str, &'static str, &'static str)],
        style: IslandStyle,
    ) -> SidebarOutcome {
        let ctx = ui.ctx().clone();
        self.builtin = builtin.to_vec();
        let (mut layout, _) = self.drawn_layout(core, ws);
        if let Some((id, height)) = &self.resize {
            layout.set_height(id, *height);
        }
        let gap = Metrics::default().gap;
        let (tabs, selected) = self.switcher_tabs(core, ws, &layout);
        let (rail, col) = column::split_rail(rect, layout.switcher, SWITCHER_CARD, gap);
        let entries = self.entries(&layout, !selected.is_empty());
        let placed = column::lay_out(&layout, &entries, col, SWITCHER_CARD, gap);
        column::publish(&ctx, rect, &placed, layout.stack.len());

        // Fills first, the content over them, the edges over that.
        let painter = ui.painter().clone();
        let cards: Vec<Rect> = placed.iter().map(|p| p.rect).chain(rail).collect();
        for card in &cards {
            paint_island(&painter, *card, &style.fill_only());
        }
        let mut outcome = SidebarOutcome { builtin: None, workspaces: None, refresh: false };
        for entry in &placed {
            match entry.id.as_str() {
                SWITCHER => self.draw_switcher(
                    ui,
                    entry.rect.shrink(Space::XS),
                    core,
                    &layout,
                    &tabs,
                    &selected,
                    false,
                    None,
                    style,
                ),
                MAIN => match builtin.iter().find(|(id, _, _)| *id == selected) {
                    Some((id, _, _)) => outcome.builtin = Some((id, entry.rect)),
                    None => outcome.refresh |= self.draw_main(ui, entry.rect, core, &selected),
                },
                WORKSPACES => outcome.workspaces = Some(self.workspaces_head(ui, entry.rect, "sidebar").1),
                id => outcome.refresh |= self.draw_island(ui, entry.rect, core, id, false),
            }
        }
        if let Some(rail) = rail {
            self.draw_switcher(ui, rail.shrink(Space::XS), core, &layout, &tabs, &selected, true, None, style);
        }
        for card in &cards {
            paint_island(&painter, *card, &style.border_only());
        }
        self.resize_handles(ui, core, &placed);
        self.finish_island_drag(&ctx, core, &layout, col, &placed, gap);
        self.take_island_menu(&ctx, core);
        outcome.refresh |= std::mem::take(&mut self.requests.refresh);
        outcome
    }

    /// Draws the aside in `rect`: its islands top to bottom, each on a card
    /// in `style`, the last taking what is left. True when one asked for a
    /// refresh.
    pub fn draw_aside(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        core: &GuiCore,
        ws: &Workspace,
        style: IslandStyle,
    ) -> bool {
        let ctx = ui.ctx().clone();
        let mut layout = core.sidebar_layout(ws);
        if let Some((id, height)) = &self.resize {
            layout.set_height(id, *height);
        }
        let gap = Metrics::default().gap;
        let entries: Vec<(usize, &str)> = (layout.aside.iter().enumerate())
            .filter(|(_, id)| self.island_label(id).is_some())
            .map(|(index, id)| (index, id.as_str()))
            .collect();
        let placed = column::lay_out(&layout, &entries, rect, SWITCHER_CARD, gap);
        sidebar_edges::publish_aside(&ctx, rect, &placed);
        let painter = ui.painter().clone();
        for entry in &placed {
            paint_island(&painter, entry.rect, &style.fill_only());
        }
        let mut refresh = false;
        for entry in &placed {
            refresh |= self.draw_island(ui, entry.rect, core, &entry.id, true);
        }
        for entry in &placed {
            paint_island(&painter, entry.rect, &style.border_only());
        }
        self.resize_handles(ui, core, &placed);
        // The sidebar may be hidden: the drag of an aside island goes on.
        self.finish_island_drag(&ctx, core, &layout, Rect::NOTHING, &[], gap);
        self.take_island_menu(&ctx, core);
        refresh | std::mem::take(&mut self.requests.refresh)
    }

    /// Acts on the choice made in an island's menu, the sidebar's or the
    /// aside's.
    fn take_island_menu(&mut self, ctx: &egui::Context, core: &GuiCore) {
        match ActionMenu::<IslandChoice>::take(ctx, island_menu()) {
            Some(IslandChoice::Tab(id)) => {
                self.open_island(core, &id);
                self.edit_layout(core, |l| {
                    l.remove(&id);
                });
            }
            Some(IslandChoice::Close(id)) => self.edit_layout(core, |l| {
                l.remove(&id);
            }),
            Some(IslandChoice::Pin(id)) => self.edit_layout(core, |l| {
                l.insert(&id, None);
            }),
            Some(IslandChoice::Tuck(id)) => self.tuck(core, &id, None),
            None => {}
        }
    }

    /// The switcher in the window toolbar, right-aligned in `rect`, when
    /// the layout puts it there. Returns the pill and the rect it took,
    /// its grip included.
    pub fn draw_toolbar_switcher(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        core: &GuiCore,
        ws: &Workspace,
    ) -> Option<(Rect, Rect)> {
        let (layout, empty) = self.drawn_layout(core, ws);
        if layout.switcher != SwitcherPlace::Toolbar {
            return None;
        }
        let (mut tabs, selected) = self.switcher_tabs(core, ws, &layout);
        // A lone tab is always the one showing: nothing to switch to, so
        // only the "…" stays, and without it no switcher at all.
        if tabs.len() <= 1 {
            tabs.clear();
        }
        let add = !self.addable(&layout, &tabs).is_empty();
        if tabs.is_empty() && !add {
            return None;
        }
        // The switcher keeps room for a "…" either way; the "…" takes a
        // full cell, so its margin matches the first tab's.
        let cells = tabs.len() as f32 * TAB_CELL_WIDTH + if add { TAB_CELL_WIDTH } else { TAB_CELL_MIN };
        let width = cells.min(rect.width() / 2.0);
        let height = STRIP_HEIGHT.min(rect.height());
        let pill = Rect::from_min_size(
            // Flush with the header's end: the sidebar card below ends there
            // too, so their right edges line up.
            pos2(rect.right() - width, rect.center().y - height / 2.0),
            vec2(width, height),
        );
        // A pill of its own, apart from the toolbar's buttons, with the
        // search field's resting hairline so the two read as one set.
        let card = IslandStyle {
            fill: self.theme.highlight.gamma_multiply(0.5),
            border: Stroke::new(Size::HAIRLINE, self.theme.separator.gamma_multiply(0.5)),
            radius: Radius::CONTROL,
        };
        paint_island(ui.painter(), pill, &card);
        let stacks = !empty && !tabs.is_empty();
        self.draw_switcher(ui, pill, core, &layout, &tabs, &selected, false, Some(stacks), card);
        // The grip that pops out beside the pill is the switcher's too: a
        // press on it must move the switcher, not the window.
        let grip = grip_rect(pill, false, ui.ctx().content_rect(), 0.0);
        Some((pill, pill.union(hit_area(grip, pill))))
    }
}
