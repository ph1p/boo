use super::*;

impl Row {
    /// Whether a pill or a head is being renamed: the header then claims
    /// the keyboard.
    pub fn renaming(&self) -> bool {
        self.renaming.is_some()
    }

    /// Drops an open rename, as when the strip goes away.
    pub fn stop_renaming(&mut self) {
        self.renaming = None;
    }

    /// Draws the strip in `rect`, laid out within `span` (from clear of the
    /// traffic lights to the title bar's right end). Adds what it occupies
    /// (for the window drag) and the actions of its clicks; returns where
    /// it ends.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        span: Range<f32>,
        cx: &Cx,
        occupied: &mut Vec<Rect>,
        actions: &mut Vec<ChromeAction>,
    ) -> f32 {
        let model = cx.model;
        let tokens = cx.tokens;
        let ctx = ui.ctx().clone();
        crate::digits::mark(ui, rect, crate::digits::Level::Workspaces);
        let workspaces = &model.workspaces;
        let count = workspaces.len();
        let active = model.active.filter(|&i| i < count);
        let ids: Vec<Id> = workspaces.iter().map(|ws| ws.id).collect();
        let now = ctx.input(|i| i.time);
        let reduced = Motion::reduced(&ctx);

        let (groups, show_last) =
            cx.core.read_settings(|settings| (settings.workspace_groups(), settings.group_shows_last_opened()));
        let groups = crate::chrome::tmux_session::with_sessions(groups);
        let group_of = workspace_menu::group_of_each(workspaces, &groups);
        let members: Vec<Vec<usize>> =
            (0..groups.len()).map(|g| (0..count).filter(|&i| group_of[i] == Some(g)).collect()).collect();

        // Recents: the loose workspaces most recently shown.
        if let Some(a) = active {
            if self.mru.touch(ids[a]) {
                self.mru.retain(&ids);
            }
        }
        let loose: Vec<usize> = (0..count).filter(|&i| !workspaces[i].pinned && group_of[i].is_none()).collect();
        let eligible: Vec<Id> = loose.iter().map(|&i| ids[i]).collect();
        let recency = self.mru.order(&ids);
        let mru: Vec<Id> = recency.iter().map(|&i| ids[i]).collect();
        // A tray shows its head and one member: the active one, else (when
        // the setting asks) the one opened last. The head drops the rest
        // down.
        let tray_pick: Vec<Option<usize>> = (0..groups.len())
            .map(|g| {
                let active = active.filter(|&a| group_of[a] == Some(g));
                let last = || recency.iter().copied().find(|&i| group_of[i] == Some(g));
                active.or_else(|| show_last.then(last).flatten())
            })
            .collect();
        let before = self.recent.clone();
        let cap = self.fits.max(RECENTS);
        let (dealt, left) = update_recents(&mut self.recent, &eligible, &mru, active.map(|a| ids[a]), cap);
        if self.started && !reduced {
            if dealt {
                self.deal_at = Some(now);
                self.dealing = self.recent.iter().copied().filter(|id| !before.contains(id)).collect();
                self.slides = self
                    .recent
                    .iter()
                    .filter_map(|id| self.xs.get(id).map(|&x| (*id, x)))
                    .filter(|(id, _)| !self.dealing.contains(id))
                    .collect();
            }
            if let Some(id) = left {
                if let Some(&width) = self.widths.get(&id) {
                    self.leaving = Some(Leaving { id, since: now, width });
                }
            }
        }
        self.started = true;
        if self.leaving.is_some_and(|l| {
            reduced || now - l.since >= f64::from(LEAVE) || !ids.contains(&l.id) || self.recent.contains(&l.id)
        }) {
            self.leaving = None;
        }
        self.xs.retain(|id, _| self.recent.contains(id));
        let position = |id: &Id| ids.iter().position(|w| w == id);
        let recents: Vec<usize> = self.recent.iter().filter_map(position).collect();
        let pinned: Vec<usize> = (0..count).filter(|&i| workspaces[i].pinned).collect();
        let trays: Vec<usize> = (0..groups.len()).filter(|&g| !members[g].is_empty()).collect();

        // Measure.
        let painter = ui.painter().with_clip_rect(rect);
        // A name being edited measures the typed text, so its pill grows
        // and shrinks as the user types.
        let renaming = self.renaming.as_ref().and_then(|rename| {
            let index = workspaces.iter().position(|ws| rename.is(&Target::Workspace(ws.id)))?;
            Some((index, rename.text.as_str()))
        });
        let names: Vec<Arc<Galley>> = workspaces
            .iter()
            .enumerate()
            .map(|(i, ws)| {
                let text = renaming.filter(|(at, _)| *at == i).map_or(ws.name.as_str(), |(_, text)| text);
                line(&painter, &ctx, text, Type::Control, tokens.text, NAME_MAX)
            })
            .collect();
        let renaming = renaming.map(|(index, _)| index);
        let branch = active
            .and_then(|a| workspaces[a].branch_name())
            .map(|b| line(&painter, &ctx, b, Type::MonoCaption, Color32::PLACEHOLDER, BRANCH_MAX));
        let mut statuses = Status::each(workspaces, &model.agents);
        // The workspace on screen shows its agents itself: its pill (and its
        // group head) carry no spinner or badge for them.
        if let Some(a) = active {
            statuses[a] = Status::Idle;
        }
        let mut frame = Frame {
            ctx: ctx.clone(),
            cx,
            painter,
            clip: rect,
            mid: rect.center().y,
            active,
            statuses,
            names,
            renaming,
            branch,
            digits: vec![None; count],
            groups,
            group_of,
            rest: Slide::at_rest(&ids),
        };
        let gap = self.gap.clone();
        let head_names: Vec<Arc<Galley>> = frame
            .groups
            .iter()
            .map(|group| {
                let edited = self.renaming.as_ref().filter(|r| r.is(&Target::Group(group.id.clone())));
                let text = edited.map_or(group.name.as_str(), |r| r.text.as_str());
                line(&frame.painter, &ctx, text, Type::Control, tokens.text_muted, NAME_MAX)
            })
            .collect();
        let edited_head = frame
            .groups
            .iter()
            .position(|group| self.renaming.as_ref().is_some_and(|r| r.is(&Target::Group(group.id.clone()))));
        let head_room = |g: usize| name_room(head_names[g].size().x, edited_head == Some(g));
        let counts: Vec<Arc<Galley>> = members
            .iter()
            .map(|m| frame.painter.layout_no_wrap(m.len().to_string(), Type::Caption.font(), tokens.text_faint))
            .collect();
        // A head sums up the members it hides: the one shown beside it
        // already shows its own status.
        let aggregate: Vec<Status> = members
            .iter()
            .enumerate()
            .map(|(g, m)| {
                Status::most_urgent(m.iter().filter(|&&i| tray_pick[g] != Some(i)).map(|&i| frame.statuses[i]))
            })
            .collect();
        let head_width = |g: usize| {
            let glyph = if aggregate[g] == Status::Idle { 0.0 } else { GLYPH_GAP + GLYPH };
            let count = GLYPH_GAP + counts[g].size().x;
            (HEAD_PAD_LEFT + CHEVRON + GLYPH_GAP + head_room(g) + count + glyph + HEAD_PAD_RIGHT).ceil()
        };
        let tray_width = |frame: &Frame, g: usize| {
            let pill = tray_pick[g].map_or(0.0, |i| TRAY_GAP + frame.pill_width(i, false));
            head_width(g) + pill
        };
        let more_label = |frame: &Frame, n: usize| {
            frame.painter.layout_no_wrap(format!("{n} more"), Type::Control.font(), tokens.text_muted)
        };
        // Room for an attention dot before the label when a hidden
        // workspace needs the user.
        let more_width = |label: &Galley, dot: bool| {
            let dot = if dot { BADGE + GLYPH_GAP } else { 0.0 };
            (MORE_PAD_LEFT + dot + label.size().x + Space::XXS + CHEVRON + MORE_PAD_RIGHT).ceil()
        };
        // Measured before the fit knows which are hidden: any loose badge
        // reserves the dot, so the button never outgrows its slot.
        let more_dot = loose.iter().any(|&i| frame.statuses[i].badges());
        let jump_key = parts::search_key(&frame.painter, frame.cx);
        let jump_width = parts::search_field_width(None, jump_key.as_deref());

        let separator = !pinned.is_empty() && (!recents.is_empty() || !trays.is_empty());
        let fixed = pinned.iter().map(|&i| frame.pill_width(i, true) + GAP).sum::<f32>()
            + if separator { SEPARATOR + GAP } else { 0.0 };
        let widths = Widths {
            fixed,
            recents: recents.iter().map(|&i| frame.pill_width(i, true)).collect(),
            active_recent: active.and_then(|a| recents.iter().position(|&i| i == a)),
            trays: trays
                .iter()
                .map(|&g| TrayWidth {
                    width: tray_width(&frame, g),
                    active: active.is_some_and(|a| members[g].contains(&a)),
                })
                .collect(),
            hidden: loose.len() - recents.len(),
            more: more_width(&more_label(&frame, count), more_dot),
            jump: jump_width,
            jump_compact: HEIGHT,
        };
        let room = span.end - span.start - HEIGHT - GAP;
        let fitted = fit(&widths, room);
        // How many loose pills the room holds beside the rest, most recent
        // first; next frame's recents grow or shrink to it.
        let trays_width: f32 = widths.trays.iter().map(|tray| tray.width + GAP).sum();
        let by_recency: Vec<usize> = recency.iter().copied().filter(|i| loose.contains(i)).collect();
        let fits = loose_fit(
            &by_recency.iter().map(|&i| frame.pill_width(i, true)).collect::<Vec<_>>(),
            room - widths.fixed - trays_width - widths.jump,
            widths.more + GAP,
        );
        if fits != self.fits {
            self.fits = fits;
            ctx.request_repaint();
        }

        // The top level in model order: loose workspaces and groups
        // interleave freely.
        let tops: Vec<top_level::TopItem> = {
            let slots: Vec<top_level::Slot> = (0..count)
                .map(|i| top_level::Slot {
                    pinned: workspaces[i].pinned,
                    group: frame.group_of[i].map(|g| frame.groups[g].id.as_str()),
                })
                .collect();
            top_level::items(&slots)
        };

        // Who shows where, and the strip's order for ⌘1-⌘9.
        let shown_recents: Vec<usize> =
            recents.iter().zip(&fitted.recents).filter(|(_, shown)| **shown).map(|(&i, _)| i).collect();
        let shown_trays: Vec<usize> =
            trays.iter().enumerate().filter(|&(t, _)| !fitted.dropped[t]).map(|(_, &g)| g).collect();
        let mut hidden: Vec<usize> = loose.iter().copied().filter(|i| !shown_recents.contains(i)).collect();
        for (t, &g) in trays.iter().enumerate() {
            if fitted.dropped[t] {
                hidden.extend(&members[g]);
            }
        }
        let mut strip: Vec<usize> = pinned.clone();
        for top in &tops {
            match top {
                top_level::TopItem::Workspace(i) if shown_recents.contains(i) => strip.push(*i),
                top_level::TopItem::Group { members: run, .. }
                    if shown_trays.iter().any(|&g| frame.group_of[run.start] == Some(g)) =>
                {
                    strip.extend(run.clone());
                }
                _ => {}
            }
        }
        publish_order(&ctx, strip.iter().map(|&i| ids[i]).collect());
        for (p, &i) in strip.iter().enumerate().take(9) {
            frame.digits[i] = Some(p as u8 + 1);
        }

        // Draw, left to right.
        self.pills.clear();
        self.heads.clear();
        self.laid.clear();
        self.runs.clear();
        let mid = frame.mid;
        let mut x = span.start;
        let mut drag = None;
        for &i in &pinned {
            let width = frame.pill_width(i, true);
            let slot = Rect::from_min_size(pos2(x, mid - HEIGHT / 2.0), vec2(width, HEIGHT));
            self.pill(ui, &frame, slot, i, Zone::Pinned, (0.0, 1.0), occupied, actions, &mut drag);
            self.laid.push(Laid::Item { index: i, span: slot.left()..slot.right() });
            x += width + GAP;
        }
        if separator {
            let bar = Rect::from_center_size(pos2(x + SEPARATOR / 2.0, mid), vec2(SEPARATOR, SEPARATOR_HEIGHT));
            frame.painter.rect_filled(bar, 0.0, tokens.border);
            x += SEPARATOR + GAP;
        }
        let since_deal = self.deal_at.map(|at| (now - at) as f32);
        let mut moving = false;
        // After the pinned pills, the top level in model order: the shown
        // recents and the trays interleave as the list does.
        for top in &tops {
            match top {
                top_level::TopItem::Workspace(i) => {
                    let i = *i;
                    if shown_recents.contains(&i) {
                        let width = frame.pill_width(i, true);
                        let slot = Rect::from_min_size(pos2(x, mid - HEIGHT / 2.0), vec2(width, HEIGHT));
                        // Newcomers deal in, one after another; the others
                        // slide over to their new places while the leaving
                        // one collapses.
                        let shift = match self.dealing.iter().position(|id| *id == ids[i]) {
                            Some(k) => {
                                let e = since_deal
                                    .map_or(1.0, |t| Motion::ease_out((t - DEAL_DELAY - DEAL_STEP * k as f32) / DEAL));
                                moving |= e < 1.0;
                                (DEAL_FROM * (1.0 - e), e)
                            }
                            None => match (self.slides.get(&ids[i]), since_deal) {
                                (Some(&from), Some(t)) => {
                                    let e = Motion::ease_out(t / LEAVE);
                                    moving |= e < 1.0;
                                    ((from - x) * (1.0 - e), 1.0)
                                }
                                _ => (0.0, 1.0),
                            },
                        };
                        self.xs.insert(ids[i], x);
                        let aside = if gap.lifts_pill(i) { 0.0 } else { gap.shift(&ctx, ids[i], slot.left()) };
                        let shift = (shift.0 + aside, shift.1);
                        self.pill(ui, &frame, slot, i, Zone::Recent, shift, occupied, actions, &mut drag);
                        self.laid.push(Laid::Item { index: i, span: slot.left()..slot.right() });
                        self.widths.insert(ids[i], width);
                        x += width + GAP;
                    } else if let Some(leaving) = self.leaving.filter(|l| l.id == ids[i]) {
                        let e = Motion::ease_out((now - leaving.since) as f32 / LEAVE);
                        let slot = Rect::from_min_size(
                            pos2(x + LEAVE_TO * e, mid - HEIGHT / 2.0),
                            vec2(leaving.width, HEIGHT),
                        );
                        // Clipped to the room it still takes, so what
                        // follows never slides under it.
                        let room =
                            Rect::from_min_size(pos2(x, rect.top()), vec2(leaving.width * (1.0 - e), rect.height()));
                        let mut faded = frame.painter.with_clip_rect(room.intersect(frame.clip));
                        faded.multiply_opacity(1.0 - e);
                        frame.paint_pill(&faded, slot, i, false, 0.0, 0.0);
                        x += (leaving.width + GAP) * (1.0 - e);
                        ctx.request_repaint();
                    }
                }
                top_level::TopItem::Group { members: run_members, .. } => {
                    let Some(g) = frame.group_of[run_members.start] else { continue };
                    let run = self.runs.len();
                    self.runs.push((g, run_members.clone()));
                    if !shown_trays.contains(&g) {
                        continue;
                    }
                    let width = tray_width(&frame, g);
                    let tray = Rect::from_min_size(pos2(x, mid - TRAY_HEIGHT / 2.0), vec2(width, TRAY_HEIGHT));
                    // A dragged tray leaves the strip: the fill stands in for
                    // it. The others make room by their edges, so a tray a
                    // pill drops into grows.
                    let lifted = gap.lifts_tray(g);
                    let (left, right) = if lifted {
                        (0.0, 0.0)
                    } else {
                        (
                            gap.shift(&ctx, ("tray", g), tray.left()),
                            gap.shift(&ctx, ("tray-end", g), tray.right() - 0.5),
                        )
                    };
                    let shown = Rect::from_min_max(tray.min + vec2(left, 0.0), tray.max + vec2(right, 0.0));
                    let rest_painter = frame.painter.clone();
                    if lifted {
                        frame.painter.multiply_opacity(0.0);
                    }
                    occupied.push(shown);
                    // The group holding the active workspace sits on a soft
                    // wash in its colour, pill high: head, slash and member
                    // read as one.
                    let wash = ctx.animate_bool_with_time(
                        egui::Id::unique(("boo.header.tray_wash", &frame.groups[g].id)),
                        frame.holds_active(g),
                        Motion::secs(&ctx, Motion::HOVER),
                    );
                    // Every other tray sits on a fainter capsule, so its
                    // head and member still read as one unit.
                    let band = Rect::from_x_y_ranges(shown.x_range(), mid - HEIGHT / 2.0..=mid + HEIGHT / 2.0);
                    let rest = tray_rest(&frame, g).lerp_to_gamma(tray_wash(&frame, g), wash);
                    frame.painter.rect_filled(band, Radius::CONTROL, rest);
                    let head = Rect::from_min_size(pos2(x + left, mid - HEIGHT / 2.0), vec2(head_width(g), HEIGHT));
                    let look = HeadLook { name: &head_names[g], count: &counts[g], aggregate: aggregate[g] };
                    self.head(ui, &frame, head, g, look, occupied, actions, &mut drag);
                    let mut px = head.right();
                    let mut pills = Vec::new();
                    if let Some(i) = tray_pick[g] {
                        // A short divider between head and member; an active
                        // member's own fill already sets it apart.
                        if frame.active != Some(i) {
                            tray_divider(&frame, g, px + TRAY_GAP / 2.0);
                        }
                        px += TRAY_GAP;
                        let width = frame.pill_width(i, false);
                        let slot = Rect::from_min_size(pos2(px, mid - HEIGHT / 2.0), vec2(width, HEIGHT));
                        let aside =
                            if gap.lifts_pill(i) || lifted { 0.0 } else { gap.shift(&ctx, ids[i], slot.left()) };
                        self.pill(ui, &frame, slot, i, Zone::Tray(g), (aside, 1.0), occupied, actions, &mut drag);
                        pills.push((i, slot.left()..slot.right()));
                        px += width;
                    }
                    frame.painter = rest_painter;
                    self.laid.push(Laid::Group {
                        run,
                        group: g,
                        members: run_members.clone(),
                        span: tray.left()..tray.right(),
                        head: head.left()..head.right(),
                        items: pills,
                    });
                    x += width + GAP;
                }
            }
        }
        if moving {
            ctx.request_repaint();
        } else {
            self.deal_at = None;
            self.dealing.clear();
            self.slides.clear();
        }
        paint_fill(&frame, &gap);
        let more = (!hidden.is_empty()).then(|| {
            let label = more_label(&frame, hidden.len());
            let dot = hidden.iter().any(|&i| frame.statuses[i].badges());
            let button = Rect::from_min_size(pos2(x, mid - HEIGHT / 2.0), vec2(more_width(&label, dot), HEIGHT));
            let button = button.translate(vec2(gap.shift(&ctx, "more", button.left()), 0.0));
            self.more(ui, &frame, button, label, &hidden, now, occupied);
            button
        });
        let end = more.map_or(x, |button| button.right() + GAP);

        // The right end: jump, then "+".
        let jump_w = if fitted.compact { HEIGHT } else { widths.jump };
        let plus_left = (span.end - HEIGHT).max(end + jump_w + GAP);
        let plus = Rect::from_min_size(pos2(plus_left, mid - HEIGHT / 2.0), vec2(HEIGHT, HEIGHT));
        let jump = Rect::from_min_size(pos2(plus.left() - GAP - jump_w, mid - HEIGHT / 2.0), vec2(jump_w, HEIGHT));
        self.jump(ui, &frame, jump, if fitted.compact { None } else { jump_key }, occupied, actions);
        // "+" asks for the folder; New Workspace (the shortcut) opens the default one.
        let tooltip = crate::chrome::tab_bar::action_tooltip("New Workspace\u{2026}", Action::OpenFolder);
        let button = Button::icon_only(Icon::Plus).square(HEIGHT, IconSize::INLINE).tooltip(tooltip);
        let response = ui.put(plus, button);
        let hover =
            ctx.animate_bool_with_time(response.id.with("edge"), response.hovered(), Motion::secs(&ctx, Motion::HOVER));
        parts::field_edge(&frame.painter, plus, frame.cx.tokens, hover);
        if response.clicked() {
            actions.push(ChromeAction::Run(Action::OpenFolder));
        }
        key_hints::register_action(&ctx, plus, Action::OpenFolder, model.mac, key_hints::Place::Bottom);
        occupied.push(plus);

        self.spring(&frame, more, now);
        match more {
            Some(button) => {
                let groups: Vec<(&str, Vec<usize>)> =
                    trays.iter().map(|&g| (frame.groups[g].name.as_str(), members[g].clone())).collect();
                let in_strip: Vec<usize> = pinned.iter().chain(&shown_recents).copied().collect();
                self.overflow(&frame, button, &hidden, &in_strip, &groups, now, actions);
            }
            None => self.popover = None,
        }
        self.group_popover(&frame, &members, now, actions);
        match drag.or_else(|| self.pop_drag(&frame)) {
            Some(drag) => self.drop(&frame, drag, actions),
            None => self.gap = self.incoming(&frame),
        }
        if self.widths.len() > count * 2 + 8 {
            self.widths.retain(|id, _| ids.contains(id));
        }
        plus.right()
    }
}
