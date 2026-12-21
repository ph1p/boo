use super::*;

impl Part for StatusBar {
    fn id(&self) -> &'static str {
        "status-bar"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Bottom
    }

    fn extent(&self, _cx: &Cx) -> f32 {
        STATUS_BAR_HEIGHT
    }

    fn keyboard(&self, _cx: &Cx) -> Keyboard {
        if self.popover.is_some() {
            Keyboard::Field
        } else {
            Keyboard::None
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, rect: egui::Rect, cx: &Cx, plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let ctx = ui.ctx().clone();
        let theme = plugins.theme().clone();
        let terminal = plugins.terminal().clone();
        let items = plugins.status_items(cx.core, &ctx);
        let external: Vec<IpcSegment> =
            cx.core.handler().with_state(|state| state.status.segments().cloned().collect());
        let home = std::env::var("HOME").unwrap_or_default();

        let mut segments = Vec::new();
        // Settings › Status Bar: which built-in segments show, and how.
        let look = cx.core.read_settings(Look::from_settings);
        let path = if terminal.is_remote() { terminal.cwd.clone() } else { display_path(&terminal.cwd, &home) };
        let path = styled_path(&path, look.path_style);
        let shown = |id: &str| !look.layout.is_hidden(id);
        if !path.is_empty() && shown("path") {
            let remote = terminal.is_remote();
            segments.push(Segment {
                key: "path".into(),
                icon: Some(if remote { Icon::Globe } else { Icon::Folder }),
                text: path,
                tooltip: terminal.cwd.clone(),
                color: theme.text_secondary,
                side: StatusSide::Left,
                order: PATH_ORDER,
                click: Click::Folder,
            });
        }
        if let Some(process) = shown_process(&terminal.process).filter(|_| shown("process")) {
            segments.push(Segment {
                key: "process".into(),
                icon: Some(Icon::SquareTerminal),
                text: process.to_string(),
                tooltip: format!("Running {process}"),
                color: theme.text_tertiary,
                side: StatusSide::Left,
                order: PROCESS_ORDER,
                click: Click::None,
            });
        }
        if shown("time") {
            let format = look.clock;
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
            let unix = now.as_secs() as i64;
            let local = unix + boo_app::recording::local_utc_offset(unix);
            segments.push(Segment {
                key: "time".into(),
                icon: None,
                text: clock_text(format, local),
                tooltip: String::new(),
                color: theme.text_secondary,
                side: StatusSide::Right,
                order: TIME_ORDER,
                click: Click::None,
            });
            ctx.request_repaint_after(until_tick(format, now.subsec_millis(), local));
        }
        if shown("pane-info") {
            let panes = cx.model.ws.panes();
            let tabs = panes.get(&cx.model.ws.active_pane_id()).map_or(1, |pane| pane.root_count());
            segments.push(Segment {
                key: "pane-info".into(),
                icon: None,
                text: pane_info_text(panes.len(), tabs),
                tooltip: String::new(),
                color: theme.text_tertiary,
                side: StatusSide::Right,
                order: PANE_INFO_ORDER,
                click: Click::None,
            });
        }
        // The connection of a remote session or container, first on the left.
        if shown("environment") {
            if let Some(remote) = &terminal.remote {
                segments.push(connection_segment(remote, &theme));
            }
        }
        // Listening ports of every terminal, so a server in another
        // workspace is not forgotten. The scan runs on its own thread, only
        // while this setting is on.
        if shown("ports") {
            let shells = cx.core.terminal_shells();
            let servers = port_scan::monitor().request(shells.iter().map(|shell| shell.pid).collect(), &ctx);
            if !servers.is_empty() {
                segments.push(Segment {
                    key: "ports".into(),
                    icon: None,
                    text: port_scan::label(&servers),
                    tooltip: "Listening ports".into(),
                    color: theme.text_secondary,
                    side: StatusSide::Right,
                    order: PORTS_ORDER,
                    click: Click::Ports(listening(servers, &shells)),
                });
            }
        }
        // The items that are not built in, remembered with their names so
        // the menu and Settings list them while they show nothing.
        let mut seen = Vec::new();
        let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for item in items {
            let count = counts.entry(item.plugin.clone()).or_insert(0);
            let name = if item.name.is_empty() { item.plugin.clone() } else { item.name.clone() };
            let segment = plugin_segment(*count, item, &theme);
            seen.push(entry(&segment, name));
            segments.push(segment);
            *count += 1;
        }
        let scripts = external_segments(external, &theme);
        seen.extend(scripts.iter().map(|s| entry(s, s.key.trim_start_matches("ipc/").to_string())));
        segments.extend(scripts);
        plugins.remember_status(seen);
        let known = plugins.seen_status().to_vec();
        let names = names(&known);
        let (defaults, segments) = arranged(segments, &known, &look.layout);
        plugins.set_status_items(catalog(&defaults, &known));

        let mut actions = Vec::new();
        let mut open = None;
        let mid = rect.center().y;
        let painter = ui.painter().clone();
        let font = Type::Caption.font();
        let galleys: Vec<_> =
            segments.iter().map(|s| painter.layout_no_wrap(s.text.clone(), font.clone(), s.color)).collect();
        let width = |s: &Segment, text: f32| {
            let icon =
                if s.icon.is_some() { IconSize::INLINE + if s.text.is_empty() { 0.0 } else { Space::XS } } else { 0.0 };
            CHIP_PAD * 2.0 + icon + text
        };

        // Each left chip's floor: the folder keeps MIN_PATH of text, the
        // others MIN_OTHER (or all of a shorter text).
        let lefts: Vec<usize> =
            segments.iter().enumerate().filter(|(_, s)| s.side == StatusSide::Left).map(|(i, _)| i).collect();
        let natural: Vec<f32> = lefts.iter().map(|&i| galleys[i].size().x).collect();
        let path = lefts.iter().position(|&i| segments[i].click == Click::Folder);
        // With separators on, a thin line sits in a wider gap between left chips.
        let left_gap = if look.separators { CHIP_GAP + 2.0 * Space::XS } else { CHIP_GAP };
        let chrome: f32 = lefts.iter().map(|&i| width(&segments[i], 0.0) + left_gap).sum();
        let floor: f32 = natural
            .iter()
            .enumerate()
            .map(|(at, text)| text.min(if Some(at) == path { MIN_PATH } else { MIN_OTHER }))
            .sum::<f32>()
            + chrome;

        // Right side first, right to left in reverse order, so the lowest
        // order sits nearest the middle as on the left. It never takes the
        // left side's floor.
        let mut right = rect.right() - EDGE;
        let mut placed: Vec<(usize, egui::Rect)> = Vec::new();
        for (index, segment) in segments.iter().enumerate().rev().filter(|(_, s)| s.side == StatusSide::Right) {
            let w = width(segment, galleys[index].size().x);
            if right - w < rect.left() + EDGE + floor {
                break;
            }
            placed.push((index, egui::Rect::from_center_size(pos2(right - w / 2.0, mid), vec2(w, CHIP_HEIGHT))));
            right -= w + CHIP_GAP;
        }
        // Left side: short of room, the other chips (the branch) give way
        // first, then the folder shortens in the middle.
        let room = right - (rect.left() + EDGE) - chrome - Space::SM;
        let texts = fit_left(&natural, path, room);
        let mut left = rect.left() + EDGE;
        let mut shown: Vec<Option<String>> = vec![None; segments.len()];
        for (at, &index) in lefts.iter().enumerate() {
            let segment = &segments[index];
            let mut text = texts[at];
            if text < natural[at] - 0.5 {
                let fitted = if Some(at) == path {
                    fit_middle(&painter, &segment.text, &font, text)
                } else {
                    fit_end(&painter, &segment.text, &font, text)
                };
                text = painter.layout_no_wrap(fitted.clone(), font.clone(), segment.color).size().x;
                shown[index] = Some(fitted);
            }
            let w = width(segment, text);
            if left + w > right {
                break;
            }
            if at > 0 && look.separators {
                let x = left - left_gap / 2.0;
                let half = CHIP_HEIGHT * 0.3;
                painter.line_segment([pos2(x, mid - half), pos2(x, mid + half)], Stroke::new(1.0, theme.separator));
            }
            placed.push((index, egui::Rect::from_center_size(pos2(left + w / 2.0, mid), vec2(w, CHIP_HEIGHT))));
            left += w + left_gap;
        }

        // The empty bar takes right-clicks; chips register later and sit on top.
        let bar = ui.interact(rect, egui::Id::unique("boo.status-bar"), Sense::click());
        let mut wants_menu = bar.secondary_clicked();
        let drag = drag();
        let dragged = drag.dragged(&ctx);
        let mut cells: Vec<(usize, egui::Rect)> = Vec::new();
        for (index, chip) in placed {
            cells.push((index, chip));
            let segment = &segments[index];
            let id = egui::Id::unique(("status-segment", &segment.key));
            let clickable = segment.click != Click::None;
            // Every chip senses clicks, so a press can start a drag.
            let mut response = ui.interact(chip, id, Sense::click());
            drag.arm(&response, segment.key.clone());
            wants_menu |= response.secondary_clicked();
            // The release that ends a drag is no click.
            let clicked = response.clicked() && dragged.is_none();
            let hovered = response.hovered() && dragged.is_none();
            let popup_id = id.with("popover");
            let popover_open = egui::Popup::is_id_open(&ctx, popup_id);
            let hover = ctx.animate_bool_with_time(
                id,
                clickable && (hovered || popover_open),
                Motion::secs(&ctx, Motion::HOVER),
            );
            // The dragged chip stays as a faint hole in its old place.
            let mut chip_painter = painter.clone();
            if dragged.as_deref() == Some(segment.key.as_str()) {
                chip_painter.set_opacity(0.3);
            }
            if hover > 0.0 {
                chip_painter.rect_filled(chip, Radius::SM, theme.hover_fill.gamma_multiply(hover));
            }
            let color =
                if clickable && (hovered || popover_open) { lift(segment.color, &theme) } else { segment.color };
            let text = shown[index].as_deref().unwrap_or(&segment.text);
            paint_chip(&chip_painter, chip, segment, text, color);
            // Every chip drags: the open hand, clickable or not.
            if dragged.is_none() {
                response = response.on_hover_cursor(CursorIcon::Grab);
            }
            if !segment.tooltip.is_empty() && !popover_open && dragged.is_none() {
                response = response.on_hover_text(Type::Body.rich(&segment.tooltip));
            }
            match &segment.click {
                Click::None => {}
                Click::Folder => {
                    if clicked {
                        folder_menu(!terminal.is_remote()).show_for(&ctx, id, &response);
                    }
                    if let Some(action) = ActionMenu::<FolderAction>::take(&ctx, id) {
                        actions.extend(folder_action(action, &terminal.cwd, cx, &ctx, plugins));
                    }
                }
                Click::Command(command) => {
                    if clicked && plugins.run_status_command(command, cx.core, &ctx) {
                        actions.push(ChromeAction::Refresh);
                    }
                }
                Click::Menu(items) => {
                    if clicked {
                        plugin_menu(items).show_for(&ctx, id, &response);
                    }
                    if let Some(command) = ActionMenu::<String>::take(&ctx, id) {
                        if plugins.run_status_command(&command, cx.core, &ctx) {
                            actions.push(ChromeAction::Refresh);
                        }
                    }
                }
                Click::Ports(servers) => {
                    if clicked {
                        ports_menu(servers).show_for(&ctx, id, &response);
                    }
                    if let Some(action) = ActionMenu::<PortAction>::take(&ctx, id) {
                        actions.extend(port_action(action, &ctx));
                    }
                }
                Click::Popover { plugin, key } => {
                    if clicked {
                        egui::Popup::toggle_id(&ctx, popup_id);
                    }
                    let shown = egui::Popup::new(popup_id, ctx.clone(), chip, response.layer_id)
                        .open_memory(None)
                        .align(egui::RectAlign::TOP_START)
                        .align_alternatives(&[egui::RectAlign::TOP_END, egui::RectAlign::TOP])
                        .gap(Space::XS)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .frame(popover_frame(&theme, &ctx))
                        .show(|ui| plugins.status_popover(plugin, key, ui, cx.core));
                    if let Some(inner) = shown {
                        open = Some(popup_id);
                        if inner.inner {
                            actions.push(ChromeAction::Refresh);
                        }
                    }
                }
            }
        }
        let drawn: Vec<Drawn> = cells
            .iter()
            .map(|&(index, rect)| Drawn {
                segment: &segments[index],
                text: shown[index].as_deref().unwrap_or(&segments[index].text),
                rect,
            })
            .collect();
        finish_drag(&ctx, rect, &drawn, &look.layout, &defaults, &theme, cx);
        if wants_menu {
            bar_menu(&look.layout.arrange(&defaults), &look.layout, &names).show(&ctx, menu_owner());
        }
        if let Some(action) = ActionMenu::<BarAction>::take(&ctx, menu_owner()) {
            bar_action(action, &look.layout, cx, &ctx, plugins);
        }
        // Keep a popover open after its item scrolled out of the bar? No:
        // an item that is not drawn closes its popover.
        if let Some(old) = self.popover.filter(|old| Some(*old) != open) {
            egui::Popup::close_id(&ctx, old);
        }
        self.popover = open;
        if plugins.take_refresh() {
            actions.push(ChromeAction::Refresh);
        }
        actions
    }
}
