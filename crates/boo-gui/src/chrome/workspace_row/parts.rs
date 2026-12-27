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
        // Over the close X the pill still counts as hovered; under a drag
        // nothing does.
        let busy = self.dragging(ctx);
        let pointed = response.contains_pointer() && !busy;
        let hover = ctx.animate_bool_with_time(id.with("hover"), pointed && !is_active, hover_secs);
        let dragged = ctx.dragged_id() == Some(id);
        let mut painter = frame.painter.clone();
        painter.multiply_opacity(shift.1);
        let draw = slot.translate(vec2(shift.0, 0.0));
        let chip = !matches!(zone, Zone::Tray(_));
        let renaming = frame.renaming == Some(index);
        // Hovering a pill turns its glyph into a close X: the X needs no
        // room of its own, so the pill stays as narrow as its name.
        let closable = model.workspaces.len() > 1 && !ws.pinned;
        let reach = closable && pointed && !renaming;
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
            frame.paint_pill(&painter, draw, index, chip, hover, close);
        }
        if renaming {
            // The text stays where the name was, in its type and ink; only
            // the cursor shows the name is being edited.
            let ink = frame.name_ink(index, hover);
            // As tall as the pill and centred on the name: a shorter field
            // grows downwards and drops the text below the line.
            let name = frame.name_rect(draw, index);
            let field = Rect::from_center_size(name.center(), vec2(name.width(), HEIGHT));
            let look = Look::inline(Type::Control.font(), ink, egui::Align::LEFT);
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
        spring::tab_drag::publish_workspace(ctx, index, draw.intersect(frame.clip));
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
        let pointed = response.hovered() && !self.dragging(ctx);
        let hover = ctx.animate_bool_with_time(id.with("hover"), pointed, Motion::secs(ctx, Motion::HOVER));
        let popped = self.group_pop.as_ref().is_some_and(|pop| pop.group == group.id);
        // The chevron turns down while the head drops its members down.
        let open = ctx.animate_bool_with_time(id.with("open"), popped, Motion::secs(ctx, Motion::CHEVRON));
        tray_fill(frame, painter, rect, g, hover, popped);
        let mid = rect.center().y;
        let ink = if popped { tokens.text } else { tokens.text_muted.lerp_to_gamma(tokens.text, hover) };
        let left = head_chevron(painter, rect, open, group_tint(group).unwrap_or(ink));
        let name = pos2(left, cap_top(look.name, Type::Control.size(), mid));
        let room = name_room(look.name.size().x, renaming);
        if renaming {
            // The name is edited where it stands, in its type and ink.
            let galley = Rect::from_min_size(name, vec2(room, look.name.size().y));
            let field = Rect::from_center_size(galley.center(), vec2(room, HEIGHT));
            let style = Look::inline(Type::Control.font(), ink, egui::Align::LEFT);
            inline_rename::show(&mut self.renaming, ui, field, style, actions);
        } else {
            painter.galley(name, look.name.clone(), ink);
        }
        // The member count, quiet beside the name, on its baseline.
        let top = baseline_top(look.count, Type::Caption.size(), Type::Control.size(), mid);
        let at = pos2(left + room + GLYPH_GAP, top);
        painter.galley(at, look.count.clone(), tokens.text_faint);
        let left = at.x + look.count.size().x;
        if look.aggregate != Status::Idle {
            let center = pos2(left + GLYPH_GAP + GLYPH / 2.0, mid);
            agent_status::paint(ctx, painter, id.with("status"), center, look.aggregate, None, tokens);
        }

        if crate::chrome::drag::any_active(ctx) {
            // A drag elsewhere owns the release.
        } else {
            // A click drops the members down; Rename… in its menu renames.
            if inline_rename::requested(ctx, &Target::Group(group.id.clone())) {
                self.renaming = Some(Rename::group(&group.id, &group.name));
                self.group_pop = None;
            } else if response.clicked() {
                self.group_pop = (!popped).then(|| GroupPop {
                    group: group.id.clone(),
                    opened: ctx.input(|i| i.time),
                    drag: None,
                    sprung: None,
                });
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
        search_field(ui, &frame.painter, rect, frame.cx, None, key, actions);
        occupied.push(rect);
    }
}

/// How much of the well's fill and edge a search field keeps at rest: a
/// hint of a field, not a box.
const FIELD_WELL: f32 = 0.7;
const FIELD_EDGE: f32 = 0.5;

/// A search field's hairline edge around `rect`: faint at rest, full at
/// `hover` 1. The strip's "+" wears it too, so the two read as one set.
pub(super) fn field_edge(painter: &egui::Painter, rect: Rect, tokens: &Tokens, hover: f32) {
    let edge = tokens.border.gamma_multiply(FIELD_EDGE + (1.0 - FIELD_EDGE) * hover);
    painter.rect_stroke(rect, Radius::CONTROL, Stroke::new(Size::HAIRLINE, edge), StrokeKind::Inside);
}

/// The width of a search field holding `hint` and `key`: icon, hint and
/// shortcut chip in a row.
pub fn search_field_width(hint: Option<&Galley>, key: Option<&Galley>) -> f32 {
    (JUMP_PAD_LEFT
        + IconSize::INLINE
        + hint.map_or(0.0, |hint| GLYPH_GAP + hint.size().x + Space::MD)
        + key.map_or(0.0, |key| GLYPH_GAP + kbd_width(key))
        + JUMP_PAD_RIGHT)
        .ceil()
}

/// The hint a search field shows after its icon.
pub fn search_hint(painter: &egui::Painter, cx: &Cx) -> Arc<Galley> {
    painter.layout_no_wrap("Search".into(), Type::Control.font(), cx.tokens.text_faint)
}

/// The quick switcher's shortcut, laid out for a search field's chip.
pub fn search_key(painter: &egui::Painter, cx: &Cx) -> Option<Arc<Galley>> {
    key_hints::action_label(Action::QuickSwitcher, cx.model.mac)
        .map(|key| painter.layout_no_wrap(key, Type::Caption.font(), cx.tokens.text_muted))
}

/// A quiet search field in `rect` that opens the quick switcher: a faint
/// well with a hairline edge, the search icon, then `hint` and, at the
/// end, the `key` chip. Hover brings the well and the ink up.
pub fn search_field(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    rect: Rect,
    cx: &Cx,
    hint: Option<Arc<Galley>>,
    key: Option<Arc<Galley>>,
    actions: &mut Vec<ChromeAction>,
) {
    let ctx = ui.ctx().clone();
    let tokens = cx.tokens;
    // Per window: the hover fade is keyed by its id.
    let id = egui::Id::unique("boo.header.workspace_jump").with(ctx.viewport_id());
    let response = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let hover = ctx.animate_bool_with_time(id.with("hover"), response.hovered(), Motion::secs(&ctx, Motion::HOVER));
    let well = if response.is_pointer_button_down_on() {
        tokens.hover_strong
    } else {
        tokens.theme.subtle_fill.gamma_multiply(FIELD_WELL).lerp_to_gamma(tokens.hover, hover)
    };
    painter.rect_filled(rect, Radius::CONTROL, well);
    field_edge(painter, rect, tokens, hover);
    let mid = rect.center().y;
    let ink = tokens.text_muted.lerp_to_gamma(tokens.text, hover);
    // Alone, the icon sits in the middle; with text, at the start.
    let lone = hint.is_none() && key.is_none();
    let icon_x = if lone { rect.center().x } else { rect.left() + JUMP_PAD_LEFT + IconSize::INLINE / 2.0 };
    paint_icon(painter, pos2(icon_x, mid), Icon::Search, IconSize::INLINE, ink);
    if let Some(hint) = hint {
        let at = pos2(icon_x + IconSize::INLINE / 2.0 + GLYPH_GAP, cap_top(&hint, Type::Control.size(), mid));
        painter.galley(at, hint, tokens.text_faint);
    }
    if let Some(key) = key {
        let left = rect.right() - JUMP_PAD_RIGHT - kbd_width(&key);
        paint_kbd(painter, left, mid, key, tokens);
    }
    if response.clicked() {
        actions.push(ChromeAction::Run(Action::QuickSwitcher));
    }
    key_hints::register_action(&ctx, rect, Action::QuickSwitcher, cx.model.mac, key_hints::Place::Bottom);
    response.on_hover_text(crate::chrome::tab_bar::action_tooltip("Jump to Workspace", Action::QuickSwitcher));
}

/// A group head's chevron, turned by `open`; returns where its name starts.
/// The group popover's title row shares it to sit exactly over the head.
pub(super) fn head_chevron(painter: &egui::Painter, rect: Rect, open: f32, ink: Color32) -> f32 {
    let chevron = pos2(rect.left() + HEAD_PAD_LEFT + CHEVRON / 2.0, rect.center().y);
    agent_status::paint_chevron(painter, chevron, CHEVRON, open, ink);
    chevron.x + CHEVRON / 2.0 + GLYPH_GAP
}
