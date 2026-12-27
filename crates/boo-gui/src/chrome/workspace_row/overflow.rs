use super::*;

/// A popover as shown last: kept after it closes, so it can fade back out
/// the way it came in. `closed` is when it closed, `None` while open.
#[derive(Clone, Debug)]
struct Closing<T> {
    state: T,
    /// The frame it was last shown open: a popover dropped without a frame
    /// in between (its button went away) does not fade.
    frame: u64,
    closed: Option<f64>,
}

/// Where a popover's [`Closing`] lives. Per window: each has its own row.
fn closing_id(ctx: &egui::Context, name: &'static str) -> egui::Id {
    egui::Id::unique(("boo.header.workspace_pop.closing", name)).with(ctx.viewport_id())
}

/// Records `state` as the popover shown this frame.
fn remember_open<T: Clone + Send + Sync + 'static>(ctx: &egui::Context, name: &'static str, state: T) {
    let frame = ctx.cumulative_frame_nr();
    // Outside the closure: `data_mut` holds the context lock `viewport_id` needs.
    let id = closing_id(ctx, name);
    ctx.data_mut(|d| d.insert_temp(id, Closing { state, frame, closed: None }));
}

/// The popover that closed since last frame or is still fading out, and
/// how far in it still is (1 to 0, eased). `None` once it is gone.
fn closing<T: Clone + Send + Sync + 'static>(ctx: &egui::Context, name: &'static str, now: f64) -> Option<(T, f32)> {
    let id = closing_id(ctx, name);
    let frame = ctx.cumulative_frame_nr();
    let mut record = ctx.data(|d| d.get_temp::<Closing<T>>(id))?;
    let closed = match record.closed {
        Some(at) => at,
        None if record.frame + 1 >= frame && !Motion::reduced(ctx) => {
            record.closed = Some(now);
            ctx.data_mut(|d| d.insert_temp(id, record.clone()));
            now
        }
        None => {
            ctx.data_mut(|d| d.remove::<Closing<T>>(id));
            return None;
        }
    };
    let t = 1.0 - Motion::ease_out((now - closed) as f32 / POP_IN);
    if t <= 0.0 {
        ctx.data_mut(|d| d.remove::<Closing<T>>(id));
        return None;
    }
    ctx.request_repaint();
    Some((record.state, t))
}

/// What a click or drag in a popover asked for.
#[derive(Default)]
struct Picked {
    chosen: Option<usize>,
    all: bool,
    /// A row dragged out: its workspace and rect.
    lifted: Option<(usize, Rect)>,
    /// A row of a group list grabbed: it drags within the list first.
    grabbed: Option<(usize, Rect)>,
    /// Where the row dragged within its list lands: an insertion index.
    target: Option<usize>,
    /// The group list's title row clicked: it closes the list.
    title: bool,
    /// The rows as far as they show, for a tab dropped on one.
    rows: Vec<(usize, Rect)>,
}

/// A drag within a popover list after this frame.
enum Step {
    /// Still on, or over (`None`).
    Hold(Option<PopDrag>),
    /// The pointer left the popover: the row lifts out onto the strip.
    Lift(PopDrag),
}

/// Steps the drag within a popover list: a release reorders to `target`,
/// the pointer leaving `area` lifts the row out.
fn step_list_drag(
    ctx: &egui::Context,
    drag: Option<PopDrag>,
    area: Rect,
    target: Option<usize>,
    actions: &mut Vec<ChromeAction>,
) -> Step {
    let Some(drag) = drag else { return Step::Hold(None) };
    let (released, pointer) = ctx.input(|i| (!i.pointer.primary_down(), i.pointer.interact_pos()));
    if released {
        if let Some(to) = target {
            actions.push(ChromeAction::Workspace(WorkspaceOp::Reorder { from: drag.index, to }));
        }
        return Step::Hold(None);
    }
    if pointer.is_some_and(|p| !area.contains(p)) {
        return Step::Lift(drag);
    }
    Step::Hold(Some(drag))
}

/// Marks where the row dragged within `rows` (a group list, top down)
/// lands, and records it in `picked`. Call after the rows.
fn list_line(ui: &egui::Ui, rows: &[(usize, Rect)], dragging: Option<usize>, tokens: &Tokens, picked: &mut Picked) {
    let Some(from) = dragging.filter(|d| rows.iter().any(|(i, _)| i == d)) else { return };
    let Some(pointer) = ui.ctx().pointer_interact_pos() else { return };
    let Some(to) = list_drop(rows, from, pointer.y) else { return };
    picked.target = Some(to);
    let at = rows.iter().find(|(i, _)| *i == to).map(|(_, rect)| rect.top());
    let y = at.or_else(|| rows.last().map(|(_, rect)| rect.bottom())).unwrap_or_default();
    let span = rows[0].1.x_range();
    ui.painter().hline(span.min + Space::SM..=span.max - Space::SM, y, Stroke::new(2.0, tokens.focus_border));
}

impl Row {
    /// The members of a tray with no room to open, dropped down from its
    /// head while open. A click on one switches to it; Esc, a click outside
    /// or a second click on the head closes. Closed, it fades out as it
    /// came.
    pub(super) fn group_popover(
        &mut self,
        frame: &Frame,
        members: &[Vec<usize>],
        now: f64,
        actions: &mut Vec<ChromeAction>,
    ) {
        let ctx = &frame.ctx;
        let Some(mut pop) = self.group_pop.take() else {
            self.group_fade(frame, members, now);
            return;
        };
        let Some((g, head)) = self.group_head(frame, &pop.group) else { return };
        // One a dragged tab opened leaves Esc to the drag.
        let close = match pop.sprung {
            Some(sprung) => !sprung.stays(frame.active, head, spring::tab_drag::pointer(ctx)),
            None => ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)),
        };
        if close {
            self.group_fade(frame, members, now);
            return;
        }
        remember_open(ctx, "group", pop.group.clone());
        let t = if Motion::reduced(ctx) { 1.0 } else { Motion::ease_out((now - pop.opened) as f32 / POP_IN) };
        if t < 1.0 {
            ctx.request_repaint();
        }
        let reveal = now - pop.opened < f64::from(POP_IN);
        let dragging = pop.drag.map(|drag| drag.index);
        let (area, picked) = Self::group_area(frame, members, g, head, t, true, reveal, dragging);
        spring::publish_popover(ctx, area, &picked.rows);
        if let Some(sprung) = pop.sprung.as_mut() {
            sprung.area = area;
        }
        if let Some((index, from)) = picked.lifted {
            self.pop_drag = Some(PopDrag { index, zone: Zone::Tray(g), from });
            return;
        }
        if let Some((index, from)) = picked.grabbed {
            pop.drag = Some(PopDrag { index, zone: Zone::Tray(g), from });
        }
        match step_list_drag(ctx, pop.drag, area, picked.target, actions) {
            Step::Lift(drag) => {
                self.pop_drag = Some(drag);
                return;
            }
            Step::Hold(drag) => pop.drag = drag,
        }
        if let Some(index) = picked.chosen {
            if frame.active != Some(index) {
                actions.push(ChromeAction::Switch(index));
            }
            return;
        }
        // The title row covers the head: a click on it closes the list the way
        // a click on the head would.
        if picked.title {
            self.group_fade(frame, members, now);
            return;
        }
        let outside = ctx.input(|i| {
            i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !area.contains(p) && !head.contains(p))
        });
        if !outside {
            self.group_pop = Some(pop);
        }
    }

    /// The group popover fading out after it closed, while it still shows.
    fn group_fade(&self, frame: &Frame, members: &[Vec<usize>], now: f64) {
        if let Some((group, t)) = closing::<String>(&frame.ctx, "group", now) {
            if let Some((g, head)) = self.group_head(frame, &group) {
                Self::group_area(frame, members, g, head, t, false, false, None);
            }
        }
    }

    /// The group named `group` and its head's rect, while its head shows.
    fn group_head(&self, frame: &Frame, group: &str) -> Option<(usize, Rect)> {
        let g = frame.groups.iter().position(|candidate| candidate.id == group)?;
        let &(_, head) = self.heads.iter().find(|(h, _)| *h == g)?;
        Some((g, head))
    }

    /// The group popover under `head`, `t` of the way in. `live` false
    /// draws it fading out, taking no clicks. `dragging` is the member
    /// dragged within it. Returns its rect and the member clicked.
    #[allow(clippy::too_many_arguments)]
    fn group_area(
        frame: &Frame,
        members: &[Vec<usize>],
        g: usize,
        head: Rect,
        t: f32,
        live: bool,
        reveal: bool,
        dragging: Option<usize>,
    ) -> (Rect, Picked) {
        let ctx = &frame.ctx;
        let tokens = frame.cx.tokens;
        // The popover opens over its head: the title row lands where the
        // head stands, so the head reads as having opened into the list.
        let inset = TITLE_INSET + Size::HAIRLINE;
        let mut picked = Picked::default();
        let area = egui::Area::new(egui::Id::unique("boo.header.workspace_group_pop"))
            .order(egui::Order::Foreground)
            .fixed_pos(head.min - vec2(inset, inset))
            .constrain(true)
            .interactable(live)
            .show(ctx, |ui| {
                ui.multiply_opacity(t);
                egui::Frame::new()
                    .fill(tokens.floating)
                    .stroke(Stroke::new(Size::HAIRLINE, tokens.border))
                    .corner_radius(Radius::corners(Radius::ISLAND))
                    .shadow(ctx.global_style().visuals.popup_shadow)
                    .show(ui, |ui| {
                        let width = (GROUP_POP_WIDTH - 2.0).max(head.width() + 2.0 * TITLE_INSET);
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        picked.title = group_title(ui, &frame.groups[g], width, head.size(), tokens);
                        // The list unrolls down from the title as it opens. It
                        // lays out at full size and only its clip grows, so the
                        // scroll offset (and the reveal of the open workspace)
                        // never sees a shrunken viewport.
                        let unroll = if live { t } else { 1.0 };
                        let rows = members[g].len() as f32 * HEIGHT + Space::SM;
                        let full = rows.min(list_room(ui, Space::SM));
                        let (shown, _) = ui.allocate_exact_size(vec2(width, full * unroll), Sense::hover());
                        let room = Rect::from_min_max(shown.min, pos2(shown.right(), ctx.content_rect().bottom()));
                        let mut list = ui.new_child(egui::UiBuilder::new().max_rect(room));
                        list.set_clip_rect(shown.intersect(ui.clip_rect()));
                        let ui = &mut list;
                        list_scroll(ui, Space::SM, ("group", g)).show(ui, |ui| {
                            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                            let mut rows = Vec::new();
                            for &index in &members[g] {
                                let selected = frame.active == Some(index);
                                let reveal = selected && reveal;
                                let rect =
                                    Self::overflow_row(ui, frame, width, index, selected, reveal, true, &mut picked);
                                rows.push((index, rect));
                            }
                            list_line(ui, &rows, dragging, tokens, &mut picked);
                            ui.add_space(Space::SM);
                            edge_scroll(ui, live, tokens);
                        });
                    });
            });
        if !live {
            picked = Picked::default();
        }
        (area.response.rect, picked)
    }

    /// The overflow popover under `button`, while open: a filter field, the
    /// sections, and a footer. ↑↓ choose, ↵ opens, Esc or a click outside
    /// closes. Closed, it fades out as it came.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn overflow(
        &mut self,
        frame: &Frame,
        button: Rect,
        hidden: &[usize],
        in_strip: &[usize],
        groups: &[(&str, Vec<usize>)],
        now: f64,
        actions: &mut Vec<ChromeAction>,
    ) {
        let ctx = &frame.ctx;
        let workspaces = &frame.cx.model.workspaces;
        let fade = |now: f64| {
            if let Some(((query, selected), t)) = closing::<(String, usize)>(ctx, "overflow", now) {
                let mut ghost = Popover { query, selected, ..Popover::default() };
                let sections = overflow_sections(workspaces, &frame.statuses, hidden, in_strip, groups, &ghost.query);
                Self::overflow_area(frame, button, &sections, &mut ghost, t, false, false);
            }
        };
        let Some(mut pop) = self.popover.take() else {
            fade(now);
            return;
        };
        let sections = overflow_sections(workspaces, &frame.statuses, hidden, in_strip, groups, &pop.query);
        let rows: Vec<usize> = sections.iter().flat_map(|s| s.rows.iter().copied()).collect();

        // One a dragged tab opened leaves the keyboard alone, Esc to the drag.
        let sprung = pop.sprung;
        if sprung.is_some_and(|sprung| !sprung.stays(frame.active, button, spring::tab_drag::pointer(ctx))) {
            fade(now);
            return;
        }
        let pressed = |key| sprung.is_none() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        let (up, down) = (pressed(Key::ArrowUp), pressed(Key::ArrowDown));
        let (enter, escape) = (pressed(Key::Enter), pressed(Key::Escape));
        if escape {
            fade(now);
            return;
        }
        if down {
            pop.selected += 1;
        }
        if up {
            pop.selected = pop.selected.saturating_sub(1);
        }
        if sprung.is_none() {
            pop.selected = pop.selected.min(rows.len().saturating_sub(1));
        }
        let entered = if enter { rows.get(pop.selected).copied() } else { None };

        let t = if Motion::reduced(ctx) { 1.0 } else { Motion::ease_out((now - pop.opened) as f32 / POP_IN) };
        if t < 1.0 {
            ctx.request_repaint();
        }
        // The selection stays in view: on opening and on every arrow key.
        let reveal = up || down || now - pop.opened < f64::from(POP_IN);
        let (area, picked) = Self::overflow_area(frame, button, &sections, &mut pop, t, true, reveal);
        spring::publish_popover(ctx, area, &picked.rows);
        if let Some(sprung) = pop.sprung.as_mut() {
            sprung.area = area;
        }
        remember_open(ctx, "overflow", (pop.query.clone(), pop.selected));
        let zone = |index: usize| frame.group_of[index].map_or(Zone::Recent, Zone::Tray);
        if let Some((index, from)) = picked.lifted {
            self.pop_drag = Some(PopDrag { index, zone: zone(index), from });
            return;
        }
        if let Some((index, from)) = picked.grabbed {
            pop.drag = Some(PopDrag { index, zone: zone(index), from });
        }
        match step_list_drag(ctx, pop.drag, area, picked.target, actions) {
            Step::Lift(drag) => {
                self.pop_drag = Some(drag);
                return;
            }
            Step::Hold(drag) => pop.drag = drag,
        }

        if picked.all {
            actions.push(ChromeAction::Run(Action::QuickSwitcher));
            return;
        }
        if let Some(index) = picked.chosen.or(entered) {
            if frame.active != Some(index) {
                actions.push(ChromeAction::Switch(index));
            }
            return;
        }
        let outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer.interact_pos().is_some_and(|p| !area.contains(p) && !button.contains(p))
        });
        if !outside {
            self.popover = Some(pop);
        }
    }

    /// The overflow popover under `button`, `t` of the way in. `live` false
    /// draws it fading out, taking no clicks. Returns its rect and what was
    /// clicked.
    fn overflow_area(
        frame: &Frame,
        button: Rect,
        sections: &[Section],
        pop: &mut Popover,
        t: f32,
        live: bool,
        reveal: bool,
    ) -> (Rect, Picked) {
        let ctx = &frame.ctx;
        let cx = frame.cx;
        let tokens = cx.tokens;
        let empty = sections.iter().all(|s| s.rows.is_empty());
        let mut picked = Picked::default();
        let top = button.bottom() + Space::SM - POP_DROP * (1.0 - t);
        let left = (button.right() - POP_WIDTH).max(Space::SM);
        let area = egui::Area::new(egui::Id::unique("boo.header.workspace_overflow"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos2(left, top))
            .constrain(true)
            .interactable(live)
            .show(ctx, |ui| {
                ui.multiply_opacity(t);
                egui::Frame::new()
                    .fill(tokens.floating)
                    .stroke(Stroke::new(Size::HAIRLINE, tokens.border))
                    .corner_radius(Radius::corners(Radius::ISLAND))
                    .shadow(ctx.global_style().visuals.popup_shadow)
                    .show(ui, |ui| {
                        let width = POP_WIDTH - 2.0;
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        if !live {
                            pop.focus = false;
                        }
                        filter_field(ui, pop, width, tokens);

                        list_scroll(ui, POP_FOOTER + Space::SM, "overflow").show(ui, |ui| {
                            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                            if empty {
                                let (rect, _) = ui.allocate_exact_size(vec2(width, 2.0 * HEIGHT), Sense::hover());
                                ui.painter().text(
                                    rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    "No workspace matches.",
                                    Type::Control.font(),
                                    tokens.text_faint,
                                );
                                return;
                            }
                            let mut n = 0;
                            let dragging = pop.drag.map(|drag| drag.index);
                            for section in sections {
                                section_title(ui, section, width, tokens);
                                let mut rows = Vec::new();
                                for &index in &section.rows {
                                    let selected = n == pop.selected;
                                    let reveal = selected && reveal;
                                    let reorders = section.reorders;
                                    let rect = Self::overflow_row(
                                        ui,
                                        frame,
                                        width,
                                        index,
                                        selected,
                                        reveal,
                                        reorders,
                                        &mut picked,
                                    );
                                    rows.push((index, rect));
                                    n += 1;
                                }
                                if section.reorders {
                                    list_line(ui, &rows, dragging, tokens, &mut picked);
                                }
                            }
                            ui.add_space(Space::SM);
                            edge_scroll(ui, live, tokens);
                        });

                        picked.all = footer(ui, width, cx.model.mac, tokens);
                    });
            });
        if !live {
            picked = Picked::default();
        }
        (area.response.rect, picked)
    }

    /// One row of the popover: glyph, name, branch, and the status word
    /// when it asks for the user, else the shortcut. Records a click or a
    /// drag in `picked` and returns its rect.
    /// `reveal` scrolls the row into view. A row that `reorders` (of a
    /// group list) drags within its list first, dimmed while it does.
    #[allow(clippy::too_many_arguments)]
    fn overflow_row(
        ui: &mut egui::Ui,
        frame: &Frame,
        width: f32,
        index: usize,
        selected: bool,
        reveal: bool,
        reorders: bool,
        picked: &mut Picked,
    ) -> Rect {
        let ctx = &frame.ctx;
        let tokens = frame.cx.tokens;
        let ws = &frame.cx.model.workspaces[index];
        let (outer, _) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::hover());
        if reveal {
            ui.scroll_to_rect(outer, None);
        }
        let rect = outer.shrink2(vec2(Space::SM, 0.0));
        picked.rows.push((index, rect.intersect(ui.clip_rect())));
        let id = egui::Id::unique(("boo.header.workspace_overflow.row", ws.id));
        // A pinned workspace stays put, as its pill does.
        let sense = if ws.pinned { Sense::click() } else { Sense::click_and_drag() };
        let response = ui.interact(rect, id, sense).on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() {
            picked.chosen = Some(index);
        }
        if response.drag_started() {
            let place = Some((index, rect));
            if reorders {
                picked.grabbed = place;
            } else {
                picked.lifted = place;
            }
        }
        // The same menu as the pill's; Rename… in it opens the edit dialog.
        let group = frame.group_of.get(index).copied().flatten();
        workspace_menu::workspace_menu(&response, &frame.cx.model.workspaces, index, group, &frame.groups);
        let lifted = reorders && response.dragged();
        let mut painter = ui.painter().clone();
        if lifted {
            // The row stays behind as a faint trace; its ghost follows the pointer.
            painter.multiply_opacity(0.3);
        }
        if selected {
            painter.rect_filled(rect, Radius::CONTROL, tokens.accent.gamma_multiply(WASH));
        } else if response.hovered() && !lifted {
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover);
        }
        Self::paint_row(&painter, frame, rect, index);
        if lifted {
            // Up and down the list only, held where it was grabbed.
            let press = ctx.input(|i| i.pointer.press_origin());
            let dy = match (press, ctx.pointer_interact_pos()) {
                (Some(press), Some(pointer)) => pointer.y - press.y,
                _ => 0.0,
            };
            let ghost = rect.translate(vec2(0.0, dy));
            crate::chrome::drag::paint_ghost(ctx, "workspace_list_row", ghost, Radius::CONTROL, |painter| {
                painter.rect_filled(ghost, Radius::CONTROL, tokens.floating);
                if selected {
                    painter.rect_filled(ghost, Radius::CONTROL, tokens.accent.gamma_multiply(WASH));
                }
                let edge = Stroke::new(Size::HAIRLINE, tokens.border);
                painter.rect_stroke(ghost, Radius::CONTROL, edge, StrokeKind::Inside);
                Self::paint_row(painter, frame, ghost, index);
            });
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        rect
    }

    /// A popover row's face in `rect`: glyph, name, branch, and the status
    /// word when it asks for the user, else the shortcut.
    fn paint_row(painter: &egui::Painter, frame: &Frame, rect: Rect, index: usize) {
        let ctx = &frame.ctx;
        let tokens = frame.cx.tokens;
        let ws = &frame.cx.model.workspaces[index];
        let mid = rect.center().y;
        frame.glyph(painter, index, pos2(rect.left() + Space::SM + GLYPH / 2.0, mid));
        let left = rect.left() + Space::SM + GLYPH + GLYPH_GAP;
        let status = frame.statuses[index];
        let key = frame.digits[index]
            .and_then(|digit| key_hints::action_label(Action::SwitchWorkspace(digit), frame.cx.model.mac));
        let trailing = if status.attention() {
            let word = painter.layout_no_wrap(status.word().into(), Type::Caption.font(), status.color(tokens));
            let w = word.size().x;
            let at = pos2(rect.right() - Space::MD - w, cap_top(&word, Type::Caption.size(), mid));
            painter.galley(at, word, status.color(tokens));
            w
        } else if let Some(key) = key {
            let label = painter.layout_no_wrap(key, Type::Caption.font(), tokens.text_muted);
            let w = kbd_width(&label);
            paint_kbd(painter, rect.right() - Space::MD - w, mid, label, tokens);
            w
        } else {
            0.0
        };
        let room = rect.right() - Space::MD - trailing - Space::MD - left;
        let name = line(painter, ctx, &ws.name, Type::Control, tokens.text, room.min(NAME_MAX));
        let name_w = name.size().x;
        painter.galley(pos2(left, cap_top(&name, Type::Control.size(), mid)), name, tokens.text);
        if let Some(branch) = ws.branch_name() {
            let room = room - name_w - Space::SM;
            if room > 24.0 {
                let galley = line(painter, ctx, branch, Type::MonoCaption, tokens.text_muted, room);
                let at = pos2(left + name_w + Space::SM, cap_top(&galley, Type::MonoCaption.size(), mid));
                painter.galley(at, galley, tokens.text_muted);
            }
        }
    }
}

/// Space between the popover's edge and its title row, the head's twin.
const TITLE_INSET: f32 = Space::XS;

/// The popover's title row: a plain header at the head's place, size and
/// type, opened (chevron down), without the head's tray or count. A hairline
/// parts it from the members.
fn group_title(ui: &mut egui::Ui, group: &WorkspaceGroup, width: f32, head: egui::Vec2, tokens: &Tokens) -> bool {
    let (row, response) = ui.allocate_exact_size(vec2(width, head.y + 2.0 * TITLE_INSET), Sense::click());
    let rect = Rect::from_min_size(row.min + vec2(TITLE_INSET, TITLE_INSET), head);
    let painter = ui.painter();
    let tint = group_tint(group);
    let mid = rect.center().y;
    let left = head_chevron(painter, rect, 1.0, tint.unwrap_or(tokens.text));
    let room = (width - (left - row.left()) - 3.0 * Space::MD).max(0.0);
    let name = line(painter, ui.ctx(), &group.name, Type::Control, tokens.text, room.min(NAME_MAX));
    painter.galley(pos2(left, cap_top(&name, Type::Control.size(), mid)), name, tokens.text);
    let edge = Stroke::new(Size::HAIRLINE, tokens.border);
    painter.hline(row.x_range().shrink(Space::SM), row.bottom() - Size::HAIRLINE / 2.0, edge);
    ui.add_space(Space::XS);
    response.clicked()
}

/// The popover's filter field: a search icon and a frameless text edit on a
/// subtle well. Takes focus the frame the popover opens.
fn filter_field(ui: &mut egui::Ui, pop: &mut Popover, width: f32, tokens: &Tokens) {
    let (outer, _) = ui.allocate_exact_size(vec2(width, HEIGHT + 2.0 * Space::SM), Sense::hover());
    let field = outer.shrink(Space::SM);
    let painter = ui.painter();
    painter.rect_filled(field, Radius::CONTROL, tokens.theme.subtle_fill);
    painter.rect_stroke(field, Radius::CONTROL, Stroke::new(Size::HAIRLINE, tokens.border), StrokeKind::Inside);
    let icon = pos2(field.left() + Space::MD + IconSize::INLINE / 2.0, field.center().y);
    paint_icon(painter, icon, Icon::Search, IconSize::INLINE, tokens.text_muted);
    let text = Rect::from_min_max(
        pos2(icon.x + IconSize::INLINE / 2.0 + GLYPH_GAP, field.top()),
        pos2(field.right() - Space::MD, field.bottom()),
    );
    let before = pop.query.len();
    let edit = egui::TextEdit::singleline(&mut pop.query)
        .frame(egui::Frame::NONE)
        .hint_text(Type::Body.rich("Filter workspaces").color(tokens.text_faint))
        .font(Type::Control.font())
        .text_color(tokens.text)
        .align(egui::Align2::LEFT_CENTER)
        .desired_width(text.width());
    let response = ui.put(text, edit);
    boo_plugin::style::focus_ring_at(ui, &response, field, Radius::corners(Radius::CONTROL));
    if std::mem::take(&mut pop.focus) {
        response.request_focus();
    }
    if response.changed() || pop.query.len() != before {
        pop.selected = 0;
    }
}

/// A section's title and count.
fn section_title(ui: &mut egui::Ui, section: &Section, width: f32, tokens: &Tokens) {
    let (head, _) = ui.allocate_exact_size(vec2(width, POP_SECTION), Sense::hover());
    let painter = ui.painter();
    let title = painter.layout_no_wrap(section.title.clone(), Type::CaptionStrong.font(), tokens.text_muted);
    let y = head.bottom() - Space::XS - Type::CaptionStrong.size() / 2.0;
    let left = head.left() + Space::SM + Space::MD;
    let title_w = title.size().x;
    painter.galley(pos2(left, cap_top(&title, Type::CaptionStrong.size(), y)), title, tokens.text_muted);
    let count = painter.layout_no_wrap(section.rows.len().to_string(), Type::Caption.font(), tokens.text_faint);
    let at = pos2(left + title_w + Space::SM, cap_top(&count, Type::Caption.size(), y));
    painter.galley(at, count, tokens.text_faint);
}

/// The popover's footer: "↵ Open" on the left, "⌘P All" on the right.
/// Returns whether "All" was clicked.
fn footer(ui: &mut egui::Ui, width: f32, mac: bool, tokens: &Tokens) -> bool {
    let (foot, _) = ui.allocate_exact_size(vec2(width, POP_FOOTER), Sense::hover());
    let painter = ui.painter();
    painter.hline(foot.x_range(), foot.top(), Stroke::new(Size::HAIRLINE, tokens.border));
    let mid = foot.center().y;
    let open = painter.layout_no_wrap("↵ Open".into(), Type::Caption.font(), tokens.text_muted);
    let at = pos2(foot.left() + Space::LG, cap_top(&open, Type::Caption.size(), mid));
    painter.galley(at, open, tokens.text_muted);
    let key = key_hints::action_label(Action::QuickSwitcher, mac).unwrap_or_default();
    let label = format!("{key} All").trim().to_string();
    let galley = painter.layout_no_wrap(label, Type::Caption.font(), tokens.text_muted);
    let size = galley.size() + vec2(2.0 * Space::SM, 2.0 * Space::XS);
    let rect = Rect::from_min_size(pos2(foot.right() - Space::SM - size.x, mid - size.y / 2.0), size);
    let id = egui::Id::unique("boo.header.workspace_overflow.all");
    let response = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let ink = if response.hovered() { tokens.text } else { tokens.text_muted };
    if response.hovered() {
        ui.painter().rect_filled(rect, Radius::SM, tokens.hover);
    }
    let at = pos2(rect.left() + Space::SM, cap_top(&galley, Type::Caption.size(), mid));
    ui.painter().galley(at, galley, ink);
    response.clicked()
}

/// A popover list, as tall as its rows or down to the window's bottom
/// edge, less `below` (what the popover still draws under the list) and a
/// margin. It scrolls only when even that is too short; the scroll state is
/// its own per `salt`, so one list never opens at another's offset.
/// The height a list may take from the cursor down before it scrolls.
fn list_room(ui: &egui::Ui, below: f32) -> f32 {
    let bottom = ui.ctx().content_rect().bottom() - Space::SM - below - Space::SM;
    (bottom - ui.cursor().top()).max(3.0 * HEIGHT)
}

fn list_scroll(ui: &egui::Ui, below: f32, salt: impl std::hash::Hash + std::fmt::Debug) -> egui::ScrollArea {
    let max = list_room(ui, below);
    // Without the minimum a long list settles at egui's default of a
    // couple of rows instead of taking the room it has.
    egui::ScrollArea::vertical()
        .id_salt(egui::Id::unique(("boo.workspace_row.list", salt)))
        .max_height(max)
        .min_scrolled_height(max)
}

/// How near a popover list's top or bottom edge the pointer scrolls it, and
/// how fast at the very edge, in points a second.
const EDGE: f32 = 2.0 * Space::LG;
const EDGE_SPEED: f32 = 480.0;
/// How far into the list an edge with more rows beyond it fades.
const EDGE_FADE: f32 = Space::LG;

/// Marks the edges of the popover list `ui` is drawing that have more rows
/// beyond them: a fade into the popover, and a chevron under the last row.
/// While `live`, the pointer resting near such an edge scrolls the list,
/// faster the nearer. A list that hides rows shows it this way, with no
/// scroll bar to find. Call last in the scroll area, so `ui` holds every row.
fn edge_scroll(ui: &mut egui::Ui, live: bool, tokens: &Tokens) {
    let view = ui.clip_rect();
    let content = ui.min_rect();
    let above = content.top() < view.top() - 0.5;
    let below = content.bottom() > view.bottom() + 0.5;
    let fade = |edge: f32, inner: f32| {
        let mut mesh = egui::Mesh::default();
        let clear = Color32::TRANSPARENT;
        mesh.colored_vertex(pos2(view.left(), edge), tokens.floating);
        mesh.colored_vertex(pos2(view.right(), edge), tokens.floating);
        mesh.colored_vertex(pos2(view.right(), inner), clear);
        mesh.colored_vertex(pos2(view.left(), inner), clear);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        ui.painter().add(egui::Shape::mesh(mesh));
    };
    if above {
        fade(view.top(), view.top() + EDGE_FADE);
    }
    if below {
        fade(view.bottom(), view.bottom() - EDGE_FADE);
        let at = pos2(view.center().x, view.bottom() - Space::SM);
        agent_status::paint_chevron(ui.painter(), at, CHEVRON, 1.0, tokens.text_muted);
    }
    if !live {
        return;
    }
    let Some(pos) = ui.ctx().pointer_hover_pos().filter(|pos| view.contains(*pos)) else { return };
    let near = |distance: f32| (1.0 - distance / EDGE).clamp(0.0, 1.0);
    let up = if above { near(pos.y - view.top()) } else { 0.0 };
    let down = if below { near(view.bottom() - pos.y) } else { 0.0 };
    if up == down {
        return;
    }
    let dt = ui.input(|i| i.stable_dt).min(0.1);
    // A positive delta moves the rows down: it scrolls up.
    ui.scroll_with_delta(vec2(0.0, (up - down) * EDGE_SPEED * dt));
    ui.ctx().request_repaint();
}
