use super::*;

impl BooApp {
    /// The width the sidebar folds to with nothing to show (no workspace
    /// section, no panel, no island), and where the switcher shows. A drag
    /// that can land in the column opens it again once the pointer comes
    /// within its width of its edge.
    fn sidebar_fold(&mut self, ctx: &egui::Context, window: egui::Rect) -> Option<f32> {
        let (switcher, fold) = self.plugins.column_fold(&self.core, &self.model.ws);
        self.model.switcher = switcher;
        if self.model.workspaces_slot == boo_core::settings::WorkspacesSlot::Sidebar && !self.model.workspaces_in_pane()
        {
            return None;
        }
        let fold = fold?;
        let reach = self.model.sidebar_width + boo_plugin::style::Space::XL;
        let near = ctx.pointer_latest_pos().is_some_and(|p| {
            if self.model.sidebar_left {
                p.x < window.left() + reach
            } else {
                p.x > window.right() - reach
            }
        });
        let dragging = crate::plugin_host::column_drag(ctx);
        if dragging && !near && self.model.sidebar_visible {
            self.paint_sidebar_reach(ctx, window, reach);
        }
        (!(near && dragging)).then_some(fold)
    }

    /// While something that can land in a folded sidebar drags elsewhere:
    /// where the sidebar opens, a faint zone at its window edge with a bar
    /// on the edge, so the way back is in sight.
    fn paint_sidebar_reach(&self, ctx: &egui::Context, window: egui::Rect, reach: f32) {
        use boo_plugin::style::{Radius, Space};
        let left = self.model.sidebar_left;
        let x = if left { window.left()..=window.left() + reach } else { window.right() - reach..=window.right() };
        // Under the toolbar, clear of the traffic lights, like the edge bands.
        let top = crate::chrome::sidebar_edges::published(ctx).map_or(window.top(), |e| e.area.top().max(window.top()));
        let zone = egui::Rect::from_x_y_ranges(x, top..=window.bottom());
        let accent = self.tokens.accent;
        let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("boo.sidebar.reach"));
        let painter = ctx.layer_painter(layer);
        painter.rect_filled(zone, 0.0, accent.gamma_multiply(0.04));
        let edge = if left { zone.left() + Space::XS } else { zone.right() - Space::XS };
        let bar =
            egui::Rect::from_center_size(egui::pos2(edge, zone.center().y), egui::vec2(Space::XS, zone.height() / 3.0));
        painter.rect_filled(bar, Radius::CONTROL, accent.gamma_multiply(0.6));
        ctx.request_repaint();
    }

    /// Draws the bars and side panels, then the panes, then the overlays.
    pub(super) fn draw(&mut self, ui: &mut egui::Ui, style: &TermStyle) {
        let ctx = ui.ctx().clone();
        let full = ui.max_rect();
        let painter = ui.painter().clone();
        painter.rect_filled(full, 0.0, self.tokens.window);
        let discard = self.discard();
        let mut actions = Vec::new();

        // Bars and side panels where the island layout puts them; the panes
        // get what is left. Island cards paint first, the parts over them.
        self.model.sidebar_fold = self.sidebar_fold(&ctx, full);
        let prepared = {
            let cx = Cx { model: &self.model, tokens: &self.tokens, core: &self.core, discard: discard.clone() };
            self.chrome.prepare(&ctx, &cx)
        };
        // A sidebar edge drag re-ratios the split tree: apply that before the
        // layout, so the panes move in the same frame as the sidebar.
        for action in prepared {
            match action {
                ChromeAction::SetSplitTree(_) => self.apply(&ctx, action),
                other => actions.push(other),
            }
        }
        let arranged = {
            let cx = Cx { model: &self.model, tokens: &self.tokens, core: &self.core, discard: discard.clone() };
            self.chrome.arrange_islands(full, &cx)
        };
        // A part changing size (a sidebar drag or animation) moves the panes
        // every frame: the terminals keep their grids, clipped to the pane,
        // and get one resize when it settles.
        // A window edge drag does the same: hold the grids until the size has
        // been steady for WINDOW_RESIZE_SETTLE, then fit once. A pane layout
        // change at the same window size fits at once.
        let now = std::time::Instant::now();
        let changed_at = match self.window_size {
            Some((size, at)) if size == full.size() => at,
            Some(_) => now,
            None => now.checked_sub(WINDOW_RESIZE_SETTLE).unwrap_or(now),
        };
        self.window_size = Some((full.size(), changed_at));
        let settle_left = WINDOW_RESIZE_SETTLE.saturating_sub(now.duration_since(changed_at));
        let window_resizing = !settle_left.is_zero();
        if window_resizing {
            ctx.request_repaint_after(settle_left);
        }
        let resizing = self.chrome.resizing() || self.input.dragging_divider() || window_resizing;
        let metrics = islands::Metrics::default();
        for (rect, card) in &arranged.cards {
            islands::paint_island(&painter, *rect, &islands::IslandStyle::of(card, &self.tokens, &metrics, false));
        }
        self.model.sidebar_card = arranged.sidebar_card;
        let (rest, pane_card) = (arranged.panes, arranged.pane_card);
        // Where each bar and side panel landed, for overlays that point at them.
        self.model.regions =
            arranged.slots.iter().map(|&(index, rect)| (self.chrome.parts[index].id(), rect)).collect();
        // The traffic lights center in the top bar that holds them.
        // A workspace bar on a side is a column, not a top bar.
        let top_bar =
            self.model.regions.iter().filter(|(id, rect)| {
                matches!(*id, islands::part::HEADER | "title-bar") && rect.width() > rect.height()
            });
        let header = top_bar.min_by(|a, b| a.1.top().total_cmp(&b.1.top())).map(|(_, rect)| *rect);
        if let Some(rect) = header {
            crate::native::window::set_header(ui.ctx(), ui.ctx().viewport_id(), rect);
        }
        // Where a dragged panel goes back into a shown sidebar: the window
        // edges under the toolbar, clear of the traffic lights.
        if self.model.sidebar_visible {
            let top = header.map_or(full.top(), |rect| rect.bottom());
            let area = egui::Rect::from_min_max(egui::pos2(full.left(), top), full.max);
            let column = self.core.read_settings(|s| s.sidebar_dock_column());
            crate::chrome::sidebar_edges::publish(&ctx, area, self.model.sidebar_left, column > 0);
        }
        for (index, rect) in arranged.slots {
            let cx = Cx { model: &self.model, tokens: &self.tokens, core: &self.core, discard: discard.clone() };
            actions.extend(self.chrome.parts[index].show(ui, rect, &cx, &mut self.plugins));
        }
        // Windows has no menu strip: the menus open from a button in the top
        // bar's leading inset, where macOS keeps its traffic lights.
        #[cfg(windows)]
        if let Some(at) = crate::native::caption::menu_button(ui, full, header, &self.tokens) {
            self.menu.popup(&ctx, at);
        }

        // Minimised panes wait as chips in a strip under the layout.
        let chips: Vec<(Id, String)> = self
            .model
            .ws
            .minimised_panes()
            .iter()
            .map(|m| {
                let title = self.model.ws.pane(m.id).and_then(|p| p.active_tab()).map_or("Pane", |t| t.title());
                (m.id, title.to_string())
            })
            .collect();
        let mut rest = rest;
        let tray = (!chips.is_empty()).then(|| {
            let tray = egui::Rect::from_min_max(egui::pos2(rest.left(), rest.bottom() - panes::TRAY_HEIGHT), rest.max);
            rest.max.y -= panes::TRAY_HEIGHT;
            tray
        });
        let outer = to_core(rest);
        // Workspace drops land only in a main window: say this is one.
        crate::chrome::drag::mark_main_window(&ctx);
        // The core sizes new panes and terminals of the key window.
        if self.key {
            self.core.set_container_size(boo_core::Size::new(outer.width, outer.height));
        }
        let focused_pane = self.model.ws.active_pane_id();
        // A zoomed pane fills the window: no dividers to drag.
        let tree = self.model.ws.displayed_tree();
        let (rects, dividers) = self.chrome.layout.layout(&tree, outer);
        // Where a plugin dragged out of the switcher, or the workspace list
        // lifted by its grip, can open while it drags (the drop reads the
        // last frame's).
        if crate::plugin_host::column_drag(&ctx) || crate::chrome::workspace_dock::lifted(&ctx) {
            let tiled_rects = rects.iter().map(|(id, frame)| (*id, to_egui(*frame))).collect();
            panel_drop::publish(&ctx, tiled_rects, self.model.ws.panel_pane());
        }
        let padding = self.chrome.layout.padding();
        let window_focused = ctx.input(|i| i.focused);
        let ppp = ctx.pixels_per_point();
        // A profile's font size follows the user's zoom from the default.
        let zoom = self.font.size - self.font_base;
        // The workspace's own theme and font, under each tab's profile.
        let light = ctx.system_theme() == Some(egui::Theme::Light) && self.core.read_settings(|s| s.auto_theme());
        self.looks.set_workspace(crate::profile_look::Look::of_workspace(&self.model.ws.settings, light));
        let mut areas = Vec::new();
        let mut floating_areas = Vec::new();
        let mut float_edits: Vec<FloatEdit> = Vec::new();
        let mut pane_cells = HashMap::new();
        let mut panel_refresh = false;
        let outer_rect = to_egui(outer);

        // Tiled panes first, then the floating ones in stacking order, so
        // they paint (and catch the pointer) above.
        let tiled = rects.into_iter().map(|(id, frame)| (id, frame, false));
        let floats = self
            .model
            .ws
            .floating_panes()
            .iter()
            .map(|f| (f.id, to_core(panes::float_frame(outer_rect, f.rect)), true));
        let items: Vec<(Id, boo_core::Rect, bool)> = tiled.chain(floats).collect();

        for (pane_id, full_frame, floating) in items {
            let Some(pane) = self.model.ws.pane(pane_id) else { continue };
            let pane_focused = pane_id == focused_pane;
            // Each pane is its own island; the focused one takes the focus border.
            let island = pane_card.map(|card| islands::IslandStyle::of(&card, &self.tokens, &metrics, pane_focused));
            // A pane of plugin panels: a stack of island cards like the
            // sidebar's, no tab bar. Each card's header drags its tab.
            if pane.is_panel_pane() && !floating {
                let frame = to_egui(full_frame);
                let cards: Vec<(usize, Id, String)> = pane
                    .tabs()
                    .iter()
                    .enumerate()
                    .filter_map(|(index, tab)| Some((index, tab.id, tab.state.content_state.panel()?.to_string())))
                    .collect();
                // Each card's share is saved on its tab; while a divider is
                // held (and until the model has the drop) the live heights win.
                let ids: Vec<Id> = cards.iter().map(|(_, tab, _)| *tab).collect();
                let saved: Vec<Option<f64>> =
                    cards.iter().map(|(index, ..)| pane.tabs()[*index].state.card_weight).collect();
                let live_key = egui::Id::unique(("boo.panel_card_heights", pane_id));
                let live = ctx
                    .data(|data| data.get_temp::<(Vec<Id>, Vec<f32>)>(live_key))
                    .filter(|(tabs, _)| *tabs == ids)
                    .map(|(_, heights)| heights);
                let weights = live.clone().unwrap_or_else(|| panes::card_weights(&saved));
                let rects = panes::panel_cards(frame, &weights, metrics.gap);
                let style = pane_card.map(|card| islands::IslandStyle::of(&card, &self.tokens, &metrics, false));
                for rect in &rects {
                    match &style {
                        Some(style) => islands::paint_island(&painter, *rect, &style.fill_only()),
                        None => {
                            painter.rect_filled(*rect, 0.0, self.tokens.pane);
                        }
                    }
                }
                let mut heads = Vec::new();
                for ((index, tab, panel), rect) in cards.iter().zip(&rects) {
                    // The workspace list as a card: same body as in the
                    // sidebar, its header drags it like any panel.
                    if panel == boo_core::sidebar_layout::WORKSPACES {
                        let (head, card) = self.plugins.workspaces_head(ui, *rect, *tab);
                        let cx =
                            Cx { model: &self.model, tokens: &self.tokens, core: &self.core, discard: discard.clone() };
                        self.pane_workspaces.show_card(ui, &card, &cx, &mut actions);
                        heads.push((*index, *tab, head));
                        continue;
                    }
                    let (head, refresh) = self.plugins.draw_panel_card(ui, *rect, &self.core, panel, *tab);
                    panel_refresh |= refresh;
                    if head.clicked() {
                        actions.push(ChromeAction::SelectTab { pane: pane_id, index: *index });
                    }
                    heads.push((*index, *tab, head));
                }
                if let Some(style) = &style {
                    for rect in &rects {
                        islands::paint_island(&painter, *rect, &style.border_only());
                    }
                }
                let save = |heights: Option<&[f32]>| {
                    let weights = ids.iter().enumerate().map(|(at, tab)| (*tab, heights.map(|h| f64::from(h[at]))));
                    ChromeAction::Tab(crate::chrome::tab_ops::TabOp::SetCardWeights(weights.collect()))
                };
                match panes::card_dividers(ui, pane_id, &rects, self.tokens.accent) {
                    panes::CardResize::Dragging(heights) if heights.len() == ids.len() => {
                        ctx.data_mut(|data| data.insert_temp(live_key, (ids.clone(), heights)));
                    }
                    panes::CardResize::Done(heights) if heights.len() == ids.len() => {
                        actions.push(save(Some(&heights)));
                        ctx.data_mut(|data| data.insert_temp(live_key, (ids.clone(), heights)));
                    }
                    panes::CardResize::Reset => {
                        actions.push(save(None));
                        ctx.data_mut(|data| data.remove::<(Vec<Id>, Vec<f32>)>(live_key));
                    }
                    _ => {
                        // The model has the drop: its weights take over.
                        let stored = live.as_ref().is_some_and(|live| {
                            saved
                                .iter()
                                .zip(live)
                                .all(|(saved, live)| saved.is_some_and(|s| (s as f32 - live).abs() < 0.01))
                        });
                        if stored {
                            ctx.data_mut(|data| data.remove::<(Vec<Id>, Vec<f32>)>(live_key));
                        }
                    }
                }
                let bar = egui::Rect::from_min_max(frame.min, egui::pos2(frame.right(), frame.top()));
                #[cfg(feature = "tab-drag")]
                if let Some(pane) = self.model.ws.pane(pane_id) {
                    use crate::chrome::{tab_bar, tab_drag};
                    let cx =
                        Cx { model: &self.model, tokens: &self.tokens, core: &self.core, discard: discard.clone() };
                    for (index, tab, head) in &heads {
                        tab_drag::track(head, pane_id, *index, *tab, tab_bar::face(pane, *index, &cx));
                    }
                    // A dragged panel lands between the cards; anything else
                    // only splits off the pane.
                    let ws = &self.model.ws;
                    let panel = tab_drag::dragged_tab(&ctx)
                        .and_then(|tab| ws.find_tab(tab))
                        .and_then(|(pane, index)| ws.pane(pane)?.tabs().get(index)?.state.content_state.panel())
                        .is_some();
                    if panel {
                        let slots = cards.iter().map(|(index, ..)| *index).zip(rects.iter().copied()).collect();
                        tab_drag::record_cards(&ctx, pane, frame, slots);
                    } else {
                        tab_drag::record(&ctx, pane, bar, Vec::new(), false);
                    }
                }
                #[cfg(not(feature = "tab-drag"))]
                drop(heads);
                areas.push(PaneArea { pane: pane_id, bar, body: frame, inner: frame, footer: egui::Rect::NOTHING });
                continue;
            }
            let mut frame = full_frame;
            if floating {
                panes::paint_float_shadow(&ctx, &painter, to_egui(full_frame), metrics.radius);
            }
            if let Some(island) = island {
                islands::paint_island(&painter, to_egui(full_frame), &island.fill_only());
            } else {
                // The tab bar has no fill of its own: it sits on the pane's.
                painter.rect_filled(to_egui(full_frame), 0.0, self.tokens.pane);
            }
            if floating {
                float_edits.extend(panes::float_strip(ui, pane_id, to_egui(full_frame), pane_focused, &self.tokens));
                let below = egui::Rect::from_min_max(
                    egui::pos2(to_egui(full_frame).left(), to_egui(full_frame).top() + panes::STRIP_HEIGHT),
                    to_egui(full_frame).max,
                );
                frame = to_core(below);
            }
            let (bar, body);
            {
                let cx = Cx { model: &self.model, tokens: &self.tokens, core: &self.core, discard: discard.clone() };
                (bar, body) = self.chrome.tab_bar.split_for(ui, to_egui(frame), pane, &cx);
            }

            // The active tab's profile sets the pane's padding and font; the
            // pane's style, cell and grid follow from it.
            let shown_tab = actions::active_tab_of(pane);
            let profile = pane.tabs().iter().find(|t| Some(t.id) == shown_tab).and_then(|t| t.state.profile.as_deref());
            let profiled = self.looks.style(&ctx, &self.core, profile, style, zoom);
            let pane_style = profiled.as_ref().unwrap_or(style);
            let pane_padding = self.looks.fit(&ctx, &self.core, profile, style, zoom, padding).1;
            {
                // The terminal's padding adds to the gap under the tabs: the
                // bar's contents move down by half of it, so a tab sits as far
                // from the pane's top edge as from the text below.
                let cx = Cx { model: &self.model, tokens: &self.tokens, core: &self.core, discard: discard.clone() };
                let shown = tab_bar_contents(bar, body, pane_padding);
                actions.extend(self.chrome.tab_bar.show(ui, shown, pane, pane_focused, &cx));
            }
            // Parts docked under the terminal (the compose editor) take the
            // bottom of the body: the grid keeps clear of them, so the
            // prompt stays in view.
            let footer_of = |tab: Id| {
                let cx = Cx { model: &self.model, tokens: &self.tokens, core: &self.core, discard: discard.clone() };
                self.chrome.pane_footer(&ctx, tab, &cx)
            };
            let keep = MIN_ROWS * pane_style.cell.height + 2.0 * pane_padding;
            // The docked part slides in and out; the grids below are fitted
            // to where it lands, so the terminal resizes once, not per frame.
            let docked = boo_plugin::style::Motion::ease(
                &ctx,
                egui::Id::unique(("boo.pane_footer", pane_id)).with(ctx.viewport_id()),
                shown_tab.map_or(0.0, footer_of),
                boo_plugin::style::Motion::SLIDE,
            );
            let (term_body, footer) = split_footer(body, docked, keep);
            let inner = term_body.shrink(pane_padding);
            let area = PaneArea { pane: pane_id, bar, body, inner, footer };
            if floating {
                floating_areas.push(area);
            } else {
                areas.push(area);
            }
            pane_cells.insert(pane_id, pane_style.cell);
            let grid = grid_size(inner.width(), inner.height(), pane_style.cell);
            if pane_focused && !resizing && self.key {
                self.core.set_grid(grid);
            }
            // Every tab of a shown pane gets its grid, so a background tab's program
            // already has the right size when its tab is picked. A tab's own
            // profile gives it its cell and padding.
            for tab in pane.tabs().iter().filter(|_| !resizing) {
                if let Some(view) = self.model.views.get(&tab.id) {
                    let name = tab.state.profile.as_deref();
                    let (cell, pad) = self.looks.fit(&ctx, &self.core, name, style, zoom, padding);
                    let tab_body = split_footer(body, footer_of(tab.id), MIN_ROWS * cell.height + 2.0 * pad).0;
                    let tab_inner = tab_body.shrink(pad);
                    // A pane squeezed below a couple of cells keeps its
                    // grid: a 1×1 terminal would rewrap the whole screen.
                    if tab_inner.width() < 2.0 * cell.width || tab_inner.height() < cell.height {
                        continue;
                    }
                    let cell_px = ((cell.width * ppp).round() as u16, (cell.height * ppp).round() as u16);
                    view.fit(grid_size(tab_inner.width(), tab_inner.height(), cell), cell_px);
                }
            }
            // A plugin viewer draws the tab when one handles its type; the
            // built-in views are the fallback.
            let viewer = pane.active_tab().filter(|tab| {
                tab.state.content_state.content_type() != ContentType::Terminal
                    && self.plugins.has_viewer(tab.state.content_state.content_type())
            });
            // A panel tab (an "island") draws its sidebar panel, as the
            // sidebar would.
            let panel_tab =
                pane.active_tab().and_then(|tab| Some((tab.id, tab.state.content_state.panel()?.to_string())));
            if let Some((tab, panel)) = panel_tab {
                panel_refresh |=
                    self.plugins.draw_panel(ui, body, &self.core, &panel, Some(tab), crate::plugin_host::PANEL_TOP);
            } else if let Some(tab) = viewer {
                let (id, state) = (tab.id, tab.state.content_state.clone());
                self.plugins.show_content(ui, inner, id, &state, &self.core);
            } else if let Some((tab, content)) = pane
                .active_tab()
                .and_then(|tab| content_view::body(&tab.state.content_state).map(|body| (tab.id, body)))
            {
                draw_content(ui, inner, tab, content, style, &mut self.editors, &mut self.previews);
            } else {
                let tab = actions::active_tab_of(pane);
                match tab.zip(tab.and_then(|tab| self.model.views.get(&tab))) {
                    Some((tab, view)) => {
                        let painter = if resizing { painter.with_clip_rect(inner) } else { painter.clone() };
                        paint(&painter, inner, view, pane_style, pane_focused && window_focused);
                        if let Some(mode) = self.mode.as_ref().filter(|mode| mode.tab() == tab) {
                            mode.paint(&painter, inner, pane_style.cell, view, &self.tokens);
                        }
                        // Search and quick select point at rows; none may be covered.
                        let header = !self.mode.as_ref().is_some_and(|mode| mode.tab() == tab)
                            && self.core.read_settings(|s| s.command_header());
                        let covered = crate::chrome::scrollback::show(
                            ui.ctx(),
                            term_body,
                            inner,
                            tab,
                            view,
                            pane_style,
                            header,
                            &self.tokens,
                        );
                        crate::chrome::ask_agent::show(
                            ui.ctx(),
                            inner,
                            covered,
                            tab,
                            view,
                            pane_style,
                            &self.core,
                            &self.tokens,
                        );
                    }
                    None => paint_message(&painter, inner, "No terminal: the shell did not start.", style),
                }
            }
            if pane_focused {
                self.chrome.layout.paint_focus(&painter, body, tree.leaf_count(), &self.tokens);
            }
            let recording = pane.active_tab().is_some_and(|tab| tab.state.is_recording);
            crate::recording::paint_frame(&painter, body, recording, &self.core, self.tokens.error);
            if floating {
                float_edits.extend(panes::float_handle(ui, pane_id, body, &self.tokens));
            }
            if let Some(island) = island {
                islands::paint_island(&painter, to_egui(full_frame), &island.border_only());
            }
        }
        if panel_refresh {
            self.refresh();
        }
        if let Some(tray) = tray {
            if let Some(pane) = panes::minimised_tray(ui, tray, &chips, &self.tokens) {
                self.control("restore_pane", json!({ "pane_id": pane.to_string() }));
            }
        }
        // Hit tests find the topmost floating pane first.
        floating_areas.reverse();
        floating_areas.extend(areas);
        let areas = floating_areas;
        for edit in float_edits {
            match edit {
                FloatEdit::Raise(id) => self.control("focus_pane", json!({ "pane_id": id.to_string() })),
                FloatEdit::Dock(id) => self.control("dock_pane", json!({ "pane_id": id.to_string() })),
                FloatEdit::Move(id, delta) | FloatEdit::Resize(id, delta) => {
                    let Some(current) = self.model.ws.floating_panes().iter().find(|f| f.id == id).map(|f| f.rect)
                    else {
                        continue;
                    };
                    let resize = matches!(edit, FloatEdit::Resize(..));
                    let rect = panes::float_dragged(outer_rect, current, delta, resize);
                    self.control(
                        "move_floating_pane",
                        json!({ "pane_id": id.to_string(), "x": rect.x, "y": rect.y, "width": rect.width, "height": rect.height }),
                    );
                }
            }
        }
        self.model.panes = areas;
        self.model.pane_cells = pane_cells;
        self.model.dividers = dividers;
        // Pick Pane labels the key window's panes only.
        if self.key || !self.nav.picking {
            self.nav.paint(&ctx, &painter, &self.model, &self.tokens);
        }
        {
            let cx = Cx { model: &self.model, tokens: &self.tokens, core: &self.core, discard: discard.clone() };
            actions.extend(self.chrome.tab_bar.finish(ui, &cx));
        }

        for action in std::mem::take(&mut actions) {
            self.apply(&ctx, action);
        }
        // Overlays draw over the panes, against the state the bars left.
        let discard = self.discard();
        let cx = Cx { model: &self.model, tokens: &self.tokens, core: &self.core, discard };
        for index in self.chrome.overlays(&cx) {
            actions.extend(self.chrome.parts[index].show(ui, full, &cx, &mut self.plugins));
        }
        for action in actions {
            self.apply(&ctx, action);
        }
        if !self.secondary {
            // Settings and the other native windows wear the window material too.
            let wanted = self.core.read_settings(crate::native::vibrancy::Material::of);
            let os = &self.main_windows.os;
            self.plugins.sync_native_materials(&ctx, wanted, |viewport| os.get(viewport));
        }
        if !self.secondary && self.plugins.show_windows(&ctx, &self.core) {
            self.refresh();
        }
    }
}

/// Tab and Shift+Tab belong to the terminal. egui hands keyboard focus to the
/// first (or last) focusable widget when Tab is pressed and nothing has focus,
/// which would move the keyboard to a sidebar button. Undo that move before
/// any widget asks for focus; a focused field or a dialog keeps Tab navigation.
pub(super) fn keep_tab_for_terminal(ctx: &egui::Context) {
    ctx.memory_mut(|m| {
        if m.focused().is_none() && m.top_modal_layer().is_none() {
            m.move_focus(egui::FocusDirection::None);
        }
    });
}

/// Draws a non-terminal tab: an editor, a Markdown preview, or a panel that
/// opens the content in the system's default app.
fn draw_content(
    ui: &mut egui::Ui,
    inner: egui::Rect,
    tab: Id,
    body: Body,
    style: &TermStyle,
    editors: &mut HashMap<Id, EditorView>,
    previews: &mut HashMap<Id, Option<(PathBuf, Vec<Block>)>>,
) {
    let background = crate::term_view::color(style.palette.background());
    let foreground = crate::term_view::color(style.palette.foreground());
    let builder = egui::UiBuilder::new().max_rect(inner).id_salt(("content", tab.to_string()));
    let mut child = ui.new_child(builder);
    child.set_clip_rect(inner.intersect(ui.clip_rect()));
    match body {
        Body::Editor(path) => {
            let editor = editors.entry(tab).or_insert_with(|| EditorView::open(path.clone()));
            if editor.path != path {
                *editor = EditorView::open(path);
            }
            editor.show(&mut child, style.font.clone(), background, foreground);
        }
        Body::Markdown(path) => {
            let cache = previews.entry(tab).or_default();
            content_view::show_markdown(&mut child, &path, cache, style.font.clone());
        }
        Body::External { kind, target } => content_view::show_external(&mut child, kind, &target),
        Body::Message(text) => paint_message(ui.painter(), inner, &text, style),
    }
}

/// Rows a docked part leaves the terminal, so the prompt it writes to
/// stays in view in a short pane.
const MIN_ROWS: f32 = 3.0;

/// `body` split into the terminal's part and the `height` docked parts
/// take under it. The terminal keeps `keep` of the height while the body
/// has it.
fn split_footer(body: egui::Rect, height: f32, keep: f32) -> (egui::Rect, egui::Rect) {
    let top = (body.max.y - height).max(body.min.y + keep).min(body.max.y);
    let (mut term, mut footer) = (body, body);
    term.max.y = top;
    footer.min.y = top;
    (term, footer)
}

/// Where a horizontal tab bar draws its tabs: `bar` moved down by half the
/// terminal's `padding` (at most the pill's own inset), so a pill's gap to
/// the pane's top edge matches its gap to the text. A bar beside the body
/// (vertical tabs) stays put.
fn tab_bar_contents(bar: egui::Rect, body: egui::Rect, padding: f32) -> egui::Rect {
    if (bar.bottom() - body.top()).abs() > 0.5 || bar.width() < bar.height() {
        return bar;
    }
    bar.translate(egui::vec2(0.0, (padding / 2.0).clamp(0.0, boo_plugin::style::Space::XS)))
}

#[cfg(test)]
mod tab_bar_contents_tests {
    use super::tab_bar_contents;
    use eframe::egui::{pos2, Rect};

    #[test]
    fn tabs_move_down_by_half_the_padding_up_to_the_pill_inset() {
        let bar = Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 32.0));
        let body = Rect::from_min_max(pos2(0.0, 32.0), pos2(400.0, 300.0));
        assert_eq!(tab_bar_contents(bar, body, 6.0).top(), 3.0);
        assert_eq!(tab_bar_contents(bar, body, 0.0).top(), 0.0);
        assert_eq!(tab_bar_contents(bar, body, 20.0).top(), boo_plugin::style::Space::XS);
        // A column of tabs beside the body stays put.
        let column = Rect::from_min_max(pos2(0.0, 0.0), pos2(160.0, 300.0));
        let beside = Rect::from_min_max(pos2(160.0, 0.0), pos2(400.0, 300.0));
        assert_eq!(tab_bar_contents(column, beside, 6.0), column);
    }
}
