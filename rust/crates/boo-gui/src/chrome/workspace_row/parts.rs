use super::*;

impl Row {
    /// One workspace pill in `slot`, drawn `shift` (x offset, opacity) from
    /// it. Notes a drag of it in `drag`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn pill(
        &mut self,
        ui: &mut egui::Ui,
        frame: &Frame,
        slot: Rect,
        index: usize,
        zone: Zone,
        shift: (f32, f32),
        occupied: &mut Vec<Rect>,
        actions: &mut Vec<ChromeAction>,
        drag: &mut Option<Drag>,
    ) {
        let ctx = &frame.ctx;
        let model = frame.cx.model;
        let tokens = frame.cx.tokens;
        let ws = &model.workspaces[index];
        let id = egui::Id::unique(("boo.header.workspace", ws.id));
        let sense = if zone == Zone::Pinned { Sense::click() } else { Sense::click_and_drag() };
        let response = ui.interact(slot, id, sense);
        if zone == Zone::Pinned {
            response.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
        } else {
            crate::chrome::drag::grab_on_hover(&response);
        }
        let is_active = frame.active == Some(index);
        let hover_secs = Motion::secs(ctx, Motion::HOVER);
        // Over the close X the pill still counts as hovered.
        let pointed = response.hovered() || (response.contains_pointer() && !crate::chrome::drag::any_active(ctx));
        let hover = ctx.animate_bool_with_time(id.with("hover"), pointed && !is_active, hover_secs);
        let on = ctx.animate_bool_with_time(id.with("active"), is_active, Motion::secs(ctx, Motion::HOVER));
        let dragged = ctx.dragged_id() == Some(id);
        let mut painter = frame.painter.clone();
        painter.multiply_opacity(shift.1);
        let draw = slot.translate(vec2(shift.0, 0.0));
        let chip = !matches!(zone, Zone::Tray(_));
        let renaming = frame.renaming == Some(index);
        // Hovering a pill turns its glyph into a close X: the X needs no
        // room of its own, so the pill stays as narrow as its name.
        let closable = model.workspaces.len() > 1 && !ws.pinned;
        let reach =
            closable && response.contains_pointer() && !renaming && !dragged && !crate::chrome::drag::any_active(ctx);
        let close = ctx.animate_bool_with_time(id.with("close"), reach, hover_secs);
        // The X takes clicks only once it fully shows, and never as the
        // second click of a double-click: that one renames the pill.
        let clicked_at = id.with("clicked-at");
        let now = ctx.input(|i| i.time);
        let pairing = ctx.options(|o| o.input_options.max_double_click_delay);
        let last = ctx.data(|d| d.get_temp::<f64>(clicked_at)).unwrap_or(f64::NEG_INFINITY);
        let armed = reach && close >= 1.0 && now - last > pairing;
        let mut closing = false;
        if armed {
            let spot =
                Rect::from_min_max(draw.min, pos2(draw.left() + PAD_LEFT + GLYPH + GLYPH_GAP / 2.0, draw.bottom()));
            let x = ui.interact(spot.intersect(frame.clip), id.with("close-x"), Sense::click());
            if x.hovered() {
                let center = pos2(draw.left() + PAD_LEFT + GLYPH / 2.0, draw.center().y);
                painter.circle_filled(center, GLYPH / 2.0 + Space::XXS, tokens.hover_strong);
            }
            closing = x.clicked();
        }
        if closing {
            actions.push(ChromeAction::AskClose(ws.id));
        }
        // A dragged pill leaves its place: the fill stands in for it.
        if !dragged {
            if response.is_pointer_button_down_on() && !is_active {
                painter.rect_filled(draw, Radius::CONTROL, tokens.hover_strong);
            }
            frame.paint_pill(&painter, draw, index, chip, hover, on, close);
        }
        if renaming {
            // The text stays where the name was, in its type and ink; only
            // the cursor shows the name is being edited.
            let (kind, ink) = frame.name_look(index, hover);
            // As tall as the pill and centred on the name: a shorter field
            // grows downwards and drops the text below the line.
            let name = frame.name_rect(draw, index);
            let field = Rect::from_center_size(name.center(), vec2(name.width(), HEIGHT));
            let look = Look::inline(kind.font(), ink, egui::Align::LEFT);
            inline_rename::show(&mut self.renaming, ui, field, look, actions);
        }

        if crate::chrome::drag::any_active(ctx) {
            // A drag elsewhere owns the release.
        } else if response.double_clicked() {
            // The first click of the two switched already.
            self.renaming = Some(Rename::workspace(ws.id, &ws.name));
        } else if response.clicked() && !is_active {
            actions.push(ChromeAction::Switch(index));
        }
        if response.clicked() {
            ctx.data_mut(|d| d.insert_temp(clicked_at, now));
        }
        if response.secondary_clicked() {
            let group = frame.group_of.get(index).copied().flatten();
            let mut menu = Menu::new();
            workspace_menu::workspace_items(&mut menu, &model.workspaces, index, group, &frame.groups);
            workspace_menu::show(ctx, menu);
        }
        if zone != Zone::Pinned && (dragged || response.drag_stopped()) {
            *drag = Some(Drag { what: Dragged::Pill(index, zone), released: response.drag_stopped() });
        }
        if let Some(digit) = frame.digits[index] {
            let action = Action::SwitchWorkspace(digit);
            key_hints::register_action(ctx, slot.intersect(frame.clip), action, model.mac, key_hints::Place::Bottom);
        }
        self.pills.push(Placed { index, rect: slot });
        occupied.push(slot);
    }

    /// A group's head in `rect`: chevron, name, count and, when a member
    /// has one, the most urgent status. A click collapses or expands it; a
    /// right click opens the group's menu.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn head(
        &mut self,
        ui: &mut egui::Ui,
        frame: &Frame,
        rect: Rect,
        g: usize,
        look: HeadLook,
        occupied: &mut Vec<Rect>,
        actions: &mut Vec<ChromeAction>,
        drag: &mut Option<Drag>,
    ) {
        let ctx = &frame.ctx;
        let tokens = frame.cx.tokens;
        let painter = &frame.painter;
        let group = &frame.groups[g];
        let id = egui::Id::unique(("boo.header.workspace_group", &group.id));
        let response = ui.interact(rect, id, Sense::click_and_drag());
        crate::chrome::drag::grab_on_hover(&response);
        let dragged = ctx.dragged_id() == Some(id);
        let renaming = self.renaming.as_ref().is_some_and(|r| r.is(&Target::Group(group.id.clone())));
        if dragged {
            // The origin keeps a hollow slot while the ghost follows.
            let hollow = tokens.text_faint.gamma_multiply(0.5);
            painter.rect_stroke(rect, Radius::CONTROL, Stroke::new(Size::HAIRLINE, hollow), StrokeKind::Inside);
        }
        if dragged || response.drag_stopped() {
            *drag = Some(Drag { what: Dragged::Group(g), released: response.drag_stopped() });
        }
        let hover = ctx.animate_bool_with_time(id.with("hover"), response.hovered(), Motion::secs(ctx, Motion::HOVER));
        let open = ctx.animate_bool_with_time(id.with("open"), !look.collapsed, Motion::secs(ctx, Motion::CHEVRON));
        let popped = self.group_pop.as_ref().is_some_and(|pop| pop.group == group.id);
        if popped {
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover_strong);
        } else if hover > 0.0 {
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover.gamma_multiply(hover));
        }
        let mid = rect.center().y;
        let ink = if popped { tokens.text } else { tokens.text_muted.lerp_to_gamma(tokens.text, hover) };
        let chevron = pos2(rect.left() + HEAD_PAD_LEFT + CHEVRON / 2.0, mid);
        agent_status::paint_chevron(painter, chevron, CHEVRON, open, group_tint(group).unwrap_or(ink));
        let mut left = chevron.x + CHEVRON / 2.0 + GLYPH_GAP;
        let name = pos2(left, cap_top(look.name, Type::ControlStrong.size(), mid));
        let room = name_room(look.name.size().x, renaming);
        if renaming {
            // The name is edited where it stands, in its type and ink.
            let galley = Rect::from_min_size(name, vec2(room, look.name.size().y));
            let field = Rect::from_center_size(galley.center(), vec2(room, HEIGHT));
            let style = Look::inline(Type::ControlStrong.font(), ink, egui::Align::LEFT);
            inline_rename::show(&mut self.renaming, ui, field, style, actions);
        } else {
            painter.galley(name, look.name.clone(), ink);
        }
        left += room;
        if look.collapsed {
            let badge = Rect::from_min_size(
                pos2(left + GLYPH_GAP, mid - COUNT_HEIGHT / 2.0),
                vec2((look.count.size().x + 2.0 * KBD_PAD).max(COUNT_HEIGHT), COUNT_HEIGHT),
            );
            painter.rect_filled(badge, Radius::SM, tokens.hover_strong);
            let at = pos2(
                badge.center().x - look.count.size().x / 2.0,
                cap_top(look.count, Type::CaptionStrong.size(), mid),
            );
            painter.galley(at, look.count.clone(), tokens.text_muted);
            left = badge.right();
        }
        if look.aggregate != Status::Idle {
            let center = pos2(left + GLYPH_GAP + GLYPH / 2.0, mid);
            agent_status::paint(ctx, painter, id.with("status"), center, look.aggregate, None, tokens);
        }

        if crate::chrome::drag::any_active(ctx) {
            // A drag elsewhere owns the release.
        } else {
            let toggle = || ChromeAction::Workspace(WorkspaceOp::ToggleGroup(group.id.clone()));
            // A click folds or unfolds at once; Rename… in its menu renames.
            if inline_rename::requested(ctx, &Target::Group(group.id.clone())) {
                self.renaming = Some(Rename::group(&group.id, &group.name));
                self.group_pop = None;
            } else if response.clicked() {
                if !look.collapsed {
                    actions.push(toggle());
                    if self.opened.as_deref() == Some(group.id.as_str()) {
                        self.opened = None;
                    }
                } else if look.fits_open {
                    // Kept open from now on, over the other trays.
                    if group.is_collapsed {
                        actions.push(toggle());
                    }
                    self.opened = Some(group.id.clone());
                    self.group_pop = None;
                } else {
                    // No room to open it: drop its members down.
                    let open = self.group_pop.as_ref().is_some_and(|pop| pop.group == group.id);
                    self.group_pop =
                        (!open).then(|| GroupPop { group: group.id.clone(), opened: ctx.input(|i| i.time) });
                }
            }
        }
        group_menu(&response, group);
        self.heads.push((g, rect));
        occupied.push(rect);
    }

    /// "N more": the count of workspaces out of the strip, a badge in the
    /// most urgent of their statuses. A click opens the popover.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn more(
        &mut self,
        ui: &mut egui::Ui,
        frame: &Frame,
        rect: Rect,
        label: Arc<Galley>,
        hidden: &[usize],
        now: f64,
        occupied: &mut Vec<Rect>,
    ) {
        let ctx = &frame.ctx;
        let tokens = frame.cx.tokens;
        let painter = &frame.painter;
        let id = egui::Id::unique("boo.header.workspace_more");
        let response = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let hover = ctx.animate_bool_with_time(id.with("hover"), response.hovered(), Motion::secs(ctx, Motion::HOVER));
        let open = self.popover.is_some();
        // Open or pressed, it takes the strong fill: a press darkens it before
        // the popover opens.
        if open || response.is_pointer_button_down_on() {
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover_strong);
        } else if hover > 0.0 {
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover.gamma_multiply(hover));
        }
        let mid = rect.center().y;
        let ink = if open { tokens.text } else { tokens.text_muted.lerp_to_gamma(tokens.text, hover) };
        let mut left = rect.left() + MORE_PAD_LEFT;
        // The most urgent hidden status leads the label as a dot. A corner
        // badge sat on the chevron.
        let urgent = Status::most_urgent(hidden.iter().map(|&i| frame.statuses[i]).filter(|s| s.badges()));
        if urgent.badges() {
            painter.circle_filled(pos2(left + BADGE / 2.0, mid), Size::DOT / 2.0, urgent.color(tokens));
            left += BADGE + GLYPH_GAP;
        }
        painter.galley(pos2(left, cap_top(&label, Type::Control.size(), mid)), label.clone(), ink);
        let chevron = pos2(left + label.size().x + Space::XXS + CHEVRON / 2.0, mid);
        paint_icon(painter, chevron, Icon::ChevronDown, IconSize::INLINE, ink);
        if response.clicked() {
            self.popover = if open { None } else { Some(Popover { opened: now, focus: true, ..Popover::default() }) };
        }
        if !open {
            let asking = hidden.iter().filter(|&&i| frame.statuses[i].attention()).count();
            let text = match asking {
                0 => "Show all workspaces".to_string(),
                1 => "1 hidden workspace needs you".to_string(),
                n => format!("{n} hidden workspaces need you"),
            };
            response.on_hover_text(Type::Body.rich(text));
        }
        occupied.push(rect);
    }

    /// The jump button: a search icon and, unless `key` is `None`, the
    /// quick switcher's shortcut. A click opens the quick switcher.
    pub(super) fn jump(
        &self,
        ui: &mut egui::Ui,
        frame: &Frame,
        rect: Rect,
        key: Option<Arc<Galley>>,
        occupied: &mut Vec<Rect>,
        actions: &mut Vec<ChromeAction>,
    ) {
        let ctx = &frame.ctx;
        let tokens = frame.cx.tokens;
        let painter = &frame.painter;
        let id = egui::Id::unique("boo.header.workspace_jump");
        let response = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let hover = ctx.animate_bool_with_time(id.with("hover"), response.hovered(), Motion::secs(ctx, Motion::HOVER));
        if response.is_pointer_button_down_on() {
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover_strong);
        } else if hover > 0.0 {
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover.gamma_multiply(hover));
        }
        let mid = rect.center().y;
        let ink = tokens.text_muted.lerp_to_gamma(tokens.text, hover);
        // Inline, as the "+" beside it.
        let icon_x = if key.is_some() { rect.left() + JUMP_PAD_LEFT + IconSize::INLINE / 2.0 } else { rect.center().x };
        paint_icon(painter, pos2(icon_x, mid), Icon::Search, IconSize::INLINE, ink);
        if let Some(key) = key {
            paint_kbd(painter, icon_x + IconSize::INLINE / 2.0 + GLYPH_GAP, mid, key, tokens);
        }
        if response.clicked() {
            actions.push(ChromeAction::Run(Action::QuickSwitcher));
        }
        key_hints::register_action(ctx, rect, Action::QuickSwitcher, frame.cx.model.mac, key_hints::Place::Bottom);
        response.on_hover_text(crate::chrome::tab_bar::action_tooltip("Jump to Workspace", Action::QuickSwitcher));
        occupied.push(rect);
    }
}
