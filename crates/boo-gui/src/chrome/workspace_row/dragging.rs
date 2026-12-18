use super::*;

/// How far above and below the strip a drag still aims at it: as far as a
/// release still lands home, so no release between the two does nothing.
fn band(frame: &Frame) -> Rect {
    frame.clip.expand2(vec2(Space::MD, crate::chrome::drag::DETACH_REACH))
}

impl Row {
    /// Whether a pill, a head or a popover row is being dragged: nothing
    /// in the strip then shows hover.
    pub(super) fn dragging(&self, ctx: &egui::Context) -> bool {
        self.pop_drag.is_some() || ctx.dragged_id().is_some() || crate::chrome::drag::any_active(ctx)
    }

    /// Finishes a drag: a ghost under the pointer and what the drop would
    /// do. The strip makes room where it lands among the top level or in a
    /// tray, and the dragged shape slides there; a wash marks a tray that
    /// it joins over the head, a ring a pill it stacks onto. On release,
    /// the move.
    /// The drag of a workspace lifted out of a popover: on while the
    /// button is down, released (and over) the frame it comes up.
    pub(super) fn pop_drag(&mut self, frame: &Frame) -> Option<Drag> {
        let pop = self.pop_drag.filter(|pop| pop.index < frame.cx.model.workspaces.len());
        let released = frame.ctx.input(|i| !i.pointer.primary_down());
        if pop.is_none() || released {
            self.pop_drag = None;
        }
        Some(Drag { what: Dragged::Pill(pop?.index, pop?.zone), released })
    }

    pub(super) fn drop(&mut self, frame: &Frame, drag: Drag, actions: &mut Vec<ChromeAction>) {
        let ctx = &frame.ctx;
        let tokens = frame.cx.tokens;
        self.gap = Gap::at_rest(frame.rest);
        let Some(pointer) = ctx.pointer_interact_pos() else { return };
        if !drag.released {
            self.ghost(frame, drag.what);
            self.gap.fill = self.lift(frame, drag.what);
        }
        // Out of a popover the strip has no hole to fill: room opens only
        // where a drop would insert it.
        // A pill the strip does not show was lifted out of a popover. Asked
        // of the pills, not the fill: a release frame lifts no fill.
        let from_pop = matches!(drag.what, Dragged::Pill(from, _) if !self.pills.iter().any(|p| p.index == from));
        let opens = if from_pop { self.gap.fill.take() } else { None };
        if !band(frame).contains(pointer) {
            // Far from the row: onto another window, or into one of its own.
            if let (true, Dragged::Pill(index, _)) = (drag.released, drag.what) {
                actions.extend(crate::chrome::drag::drop_away(ctx, pointer, index, frame.clip));
            }
            return;
        }
        let entries: Vec<Entry> = frame
            .cx
            .model
            .workspaces
            .iter()
            .enumerate()
            .map(|(i, ws)| Entry { pinned: ws.pinned, group: frame.group_of[i], ..Entry::default() })
            .collect();
        let top_only = matches!(drag.what, Dragged::Group(_));
        let Some((hover, nearest)) = rules::aim(&self.laid, pointer.x, GAP, top_only) else { return };
        let runs: Vec<Range<usize>> = self.runs.iter().map(|(_, run)| run.clone()).collect();
        let (op, shown) = match drag.what {
            Dragged::Pill(from, _) => match Self::resolve(hover, from, &entries, from_pop) {
                Some(Drop::JoinGroup(run)) => {
                    let Some((g, _)) = self.runs.get(run) else { return };
                    (WorkspaceOp::JoinGroup { from, group: frame.groups[*g].id.clone() }, Shown::Tray(run))
                }
                Some(Drop::Stack(onto)) => (WorkspaceOp::Stack { from, onto }, Shown::Ring(onto)),
                Some(Drop::Reorder(to)) if from_pop && entries[from].group.is_some() => {
                    (WorkspaceOp::MoveOut { from, to }, Shown::Line(nearest.pos))
                }
                Some(Drop::Reorder(to)) => (WorkspaceOp::Reorder { from, to }, Shown::Line(nearest.pos)),
                None => return,
            },
            Dragged::Group(g) => {
                let Some((_, moving)) = self.runs.iter().find(|(rg, _)| *rg == g) else { return };
                let Some(to) = rules::group_drop_index(hover.insertion, moving.clone(), &runs, &entries) else {
                    return;
                };
                // The snapped index may differ from the nearest boundary.
                let line = rules::boundaries(&self.laid, GAP, true)
                    .into_iter()
                    .find(|b| b.at == to)
                    .map_or(nearest.pos, |b| b.pos);
                (WorkspaceOp::MoveGroup { group: frame.groups[g].id.clone(), to }, Shown::Line(line))
            }
        };
        if drag.released {
            actions.push(ChromeAction::Workspace(op));
            return;
        }
        let painter = &frame.painter;
        match shown {
            Shown::Tray(run) => {
                let tray = self.laid.iter().find_map(|item| match item {
                    Laid::Group { run: r, span, .. } if *r == run => Some(span.clone()),
                    _ => None,
                });
                if let Some(span) = tray {
                    let rect = Rect::from_x_y_ranges(
                        span.start..=span.end,
                        frame.mid - TRAY_HEIGHT / 2.0..=frame.mid + TRAY_HEIGHT / 2.0,
                    );
                    painter.rect_filled(rect, Radius::ISLAND, tokens.accent.gamma_multiply(WASH));
                    let ring = Stroke::new(1.0, tokens.focus_border);
                    painter.rect_stroke(rect, Radius::ISLAND, ring, StrokeKind::Inside);
                }
            }
            Shown::Ring(onto) => {
                if let Some(pill) = self.pills.iter().find(|p| p.index == onto) {
                    painter.rect_filled(pill.rect, Radius::CONTROL, tokens.accent.gamma_multiply(WASH));
                    let ring = Stroke::new(1.0, tokens.focus_border);
                    painter.rect_stroke(pill.rect, Radius::CONTROL, ring, StrokeKind::Inside);
                }
            }
            Shown::Line(x) => {
                if from_pop {
                    self.gap.fill = opens;
                }
                self.gap.open_at(&self.laid, x);
            }
        }
    }

    /// What dropping `from` at `hover` does. A member lifted out of a
    /// dropdown also leaves its group when dropped right beside its old
    /// place, which a strip reorder counts as no move.
    fn resolve(hover: rules::Hover, from: usize, entries: &[Entry], from_pop: bool) -> Option<Drop> {
        let leaving = from_pop && hover.header.is_none() && entries.get(from).is_some_and(|e| e.group.is_some());
        rules::resolve(hover, from, entries).or_else(|| {
            (leaving && hover.insertion >= rules::first_unpinned(entries)).then_some(Drop::Reorder(hover.insertion))
        })
    }

    /// The fill for what is dragged, resting where it was lifted from.
    fn lift(&self, frame: &Frame, what: Dragged) -> Option<Fill> {
        let ctx = &frame.ctx;
        let press = ctx.input(|i| i.pointer.press_start_time()).unwrap_or_default();
        let (what, rest, gap, id) = match what {
            Dragged::Pill(from, zone) => {
                let Some(rest) = self.pills.iter().find(|p| p.index == from).map(|p| p.rect) else {
                    // Out of a popover: no rest place in the strip to give up.
                    let width = frame.pill_width(from, false);
                    let key = egui::Id::unique(("pill", from)).with(press.to_bits()).value();
                    return Some(Fill { what: Filler::Pill(from, false), left: 0.0, width, lifted: None, key });
                };
                let tray = matches!(zone, Zone::Tray(_));
                let gap = if tray { TRAY_GAP } else { GAP };
                (Filler::Pill(from, !tray), rest.x_range(), gap, egui::Id::unique(("pill", from)))
            }
            Dragged::Group(g) => {
                let span = self.laid.iter().find_map(|item| match item {
                    Laid::Group { group, span, .. } if *group == g => Some(span.clone()),
                    _ => None,
                })?;
                (Filler::Tray(g), egui::Rangef::new(span.start, span.end), GAP, egui::Id::unique(("tray", g)))
            }
        };
        let width = rest.span();
        Some(Fill {
            what,
            left: rest.min,
            width,
            lifted: Some((rest.min, width + gap)),
            key: id.with(press.to_bits()).value(),
        })
    }

    /// The room a workspace dragged in another window opens over this
    /// strip, among the top level after the pinned; offered to the drag, so
    /// a release here lands it there.
    pub(super) fn incoming(&self, frame: &Frame) -> Gap {
        let ctx = &frame.ctx;
        let mut gap = Gap::at_rest(frame.rest);
        let incoming =
            crate::chrome::drag::incoming(ctx).filter(|incoming| frame.clip.expand(Space::MD).contains(incoming.at));
        let lead = frame.cx.model.workspaces.iter().take_while(|ws| ws.pinned).count();
        let boundary = incoming.as_ref().and_then(|incoming| {
            rules::boundaries(&self.laid, GAP, true)
                .into_iter()
                .filter(|b| b.at >= lead)
                .min_by(|a, b| (a.pos - incoming.at.x).abs().total_cmp(&(b.pos - incoming.at.x).abs()))
        });
        crate::chrome::drag::offer(ctx, boundary.map(|b| b.at));
        let (Some(incoming), Some(boundary)) = (incoming, boundary) else { return gap };
        let name = line(&frame.painter, ctx, &incoming.name, Type::Control, Color32::PLACEHOLDER, NAME_MAX);
        gap.fill = Some(Fill {
            width: pill_width(name.size().x, 0.0),
            what: Filler::Incoming(name),
            left: boundary.pos,
            lifted: None,
            key: egui::Id::unique("boo.workspace_row.incoming").value(),
        });
        gap.open_at(&self.laid, boundary.pos);
        ctx.request_repaint();
        gap
    }

    /// The ghost of what is dragged, under the pointer.
    pub(super) fn ghost(&self, frame: &Frame, what: Dragged) {
        let ctx = &frame.ctx;
        let tokens = frame.cx.tokens;
        match what {
            Dragged::Pill(from, zone) => {
                let strip = self.pills.iter().find(|p| p.index == from).map(|p| p.rect);
                // Out of a popover: a pill as wide as its strip one, where
                // the row was, held where it was grabbed (within its width).
                let row = || {
                    let pop = self.pop_drag.filter(|pop| pop.index == from)?;
                    let width = frame.pill_width(from, false);
                    let press = ctx.input(|i| i.pointer.press_origin()).unwrap_or(pop.from.min);
                    let grab = (press.x - pop.from.left()).clamp(Space::SM, (width - Space::SM).max(Space::SM));
                    Some(Rect::from_min_size(pos2(press.x - grab, pop.from.top()), vec2(width, HEIGHT)))
                };
                let Some(origin) = strip.or_else(row) else { return };
                let ghost = self.on_row(frame, follow(ctx, origin));
                let chip = strip.is_some() && !matches!(zone, Zone::Tray(_));
                // Far from the row, a release opens a window: the ghost shows one.
                if let Some(pointer) = ctx.pointer_interact_pos() {
                    let name = &frame.cx.model.workspaces[from].name;
                    let t = crate::chrome::drag::follow_away(ctx, pointer, frame.clip, name);
                    if t > 0.0 {
                        let away = (pointer, t);
                        return crate::chrome::drag::paint_window_ghost(
                            ctx,
                            "workspace_pill",
                            away,
                            ghost,
                            Radius::CONTROL,
                            name,
                            tokens,
                        );
                    }
                }
                crate::chrome::drag::paint_ghost(ctx, "workspace_pill", ghost, Radius::CONTROL, |painter| {
                    painter.rect_filled(ghost, Radius::CONTROL, tokens.floating);
                    frame.paint_pill(painter, ghost, from, chip, 0.0, 0.0);
                });
            }
            Dragged::Group(g) => {
                let Some(&(_, head)) = self.heads.iter().find(|(h, _)| *h == g) else { return };
                let ghost = self.on_row(frame, follow(ctx, head));
                let group = &frame.groups[g];
                let name = line(&frame.painter, ctx, &group.name, Type::Control, tokens.text, NAME_MAX);
                crate::chrome::drag::paint_ghost(ctx, "workspace_group", ghost, Radius::CONTROL, |painter| {
                    painter.rect_filled(ghost, Radius::CONTROL, tokens.floating);
                    let mid = ghost.center().y;
                    let chevron = pos2(ghost.left() + HEAD_PAD_LEFT + CHEVRON / 2.0, mid);
                    let ink = group_tint(group).unwrap_or(tokens.text_muted);
                    agent_status::paint_chevron(painter, chevron, CHEVRON, 1.0, ink);
                    let left = chevron.x + CHEVRON / 2.0 + GLYPH_GAP;
                    painter.galley(pos2(left, cap_top(&name, Type::Control.size(), mid)), name, tokens.text);
                });
            }
        }
    }
}

impl Row {
    /// `ghost` held on the strip's row while the pointer is near it, so a
    /// drag along the strip does not wander up and down; free once it heads
    /// away.
    fn on_row(&self, frame: &Frame, ghost: Rect) -> Rect {
        let ctx = &frame.ctx;
        let near = ctx.pointer_interact_pos().is_some_and(|pointer| band(frame).contains(pointer));
        let id = egui::Id::unique("boo.workspace_row.ghost_on_row").with(ctx.viewport_id());
        let t = ctx.animate_bool_with_time(id, near, Motion::secs(ctx, Motion::HOVER));
        ghost.translate(vec2(0.0, (frame.mid - ghost.center().y) * t))
    }
}
