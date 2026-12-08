use super::*;

impl Row {
    /// The members of a tray with no room to open, dropped down from its
    /// head while open. A click on one switches to it; Esc, a click outside
    /// or a second click on the head closes.
    pub(super) fn group_popover(
        &mut self,
        frame: &Frame,
        members: &[Vec<usize>],
        now: f64,
        actions: &mut Vec<ChromeAction>,
    ) {
        let Some(pop) = self.group_pop.take() else { return };
        let Some(g) = frame.groups.iter().position(|group| group.id == pop.group) else { return };
        let Some(&(_, head)) = self.heads.iter().find(|(h, _)| *h == g) else { return };
        let ctx = &frame.ctx;
        let tokens = frame.cx.tokens;
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            return;
        }
        let section = Section { title: frame.groups[g].name.clone(), rows: members[g].clone() };
        let t = if Motion::reduced(ctx) { 1.0 } else { ease_out((now - pop.opened) as f32 / POP_IN) };
        if t < 1.0 {
            ctx.request_repaint();
        }
        let top = head.bottom() + Space::SM - POP_DROP * (1.0 - t);
        let mut chosen = None;
        let area = egui::Area::new(egui::Id::unique("boo.header.workspace_group_pop"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos2(head.left() - Space::SM, top))
            .constrain(true)
            .show(ctx, |ui| {
                ui.multiply_opacity(t);
                egui::Frame::new()
                    .fill(tokens.floating)
                    .stroke(Stroke::new(1.0, tokens.border))
                    .corner_radius(Radius::corners(Radius::ISLAND))
                    .shadow(ctx.global_style().visuals.popup_shadow)
                    .show(ui, |ui| {
                        let width = GROUP_POP_WIDTH - 2.0;
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        section_title(ui, &section, width, tokens);
                        egui::ScrollArea::vertical().max_height(POP_LIST_MAX).show(ui, |ui| {
                            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                            for &index in &section.rows {
                                let selected = frame.active == Some(index);
                                if Self::overflow_row(ui, frame, width, index, selected) {
                                    chosen = Some(index);
                                }
                            }
                            ui.add_space(Space::SM);
                        });
                    });
            });
        if let Some(index) = chosen {
            if frame.active != Some(index) {
                actions.push(ChromeAction::Switch(index));
            }
            return;
        }
        let outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p) && !head.contains(p))
        });
        if !outside {
            self.group_pop = Some(pop);
        }
    }

    /// The overflow popover under `button`, while open: a filter field, the
    /// sections, and a footer. ↑↓ choose, ↵ opens, Esc or a click outside
    /// closes.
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
        let Some(mut pop) = self.popover.take() else { return };
        let ctx = &frame.ctx;
        let cx = frame.cx;
        let tokens = cx.tokens;
        let workspaces = &cx.model.workspaces;
        let sections = overflow_sections(workspaces, &frame.statuses, hidden, in_strip, groups, &pop.query);
        let rows: Vec<usize> = sections.iter().flat_map(|s| s.rows.iter().copied()).collect();

        let (up, down, enter, escape) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if escape {
            return;
        }
        if down {
            pop.selected += 1;
        }
        if up {
            pop.selected = pop.selected.saturating_sub(1);
        }
        pop.selected = pop.selected.min(rows.len().saturating_sub(1));
        let mut chosen = if enter { rows.get(pop.selected).copied() } else { None };
        let mut all = false;

        let t = if Motion::reduced(ctx) { 1.0 } else { ease_out((now - pop.opened) as f32 / POP_IN) };
        if t < 1.0 {
            ctx.request_repaint();
        }
        let top = button.bottom() + Space::SM - POP_DROP * (1.0 - t);
        let left = (button.right() - POP_WIDTH).max(Space::SM);
        let area = egui::Area::new(egui::Id::unique("boo.header.workspace_overflow"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos2(left, top))
            .constrain(true)
            .show(ctx, |ui| {
                ui.multiply_opacity(t);
                egui::Frame::new()
                    .fill(tokens.floating)
                    .stroke(Stroke::new(1.0, tokens.border))
                    .corner_radius(Radius::corners(Radius::ISLAND))
                    .shadow(ctx.global_style().visuals.popup_shadow)
                    .show(ui, |ui| {
                        let width = POP_WIDTH - 2.0;
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        filter_field(ui, &mut pop, width, tokens);

                        egui::ScrollArea::vertical().max_height(POP_LIST_MAX).show(ui, |ui| {
                            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                            if rows.is_empty() {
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
                            for section in &sections {
                                section_title(ui, section, width, tokens);
                                for &index in &section.rows {
                                    let selected = n == pop.selected;
                                    if Self::overflow_row(ui, frame, width, index, selected) {
                                        chosen = Some(index);
                                    }
                                    n += 1;
                                }
                            }
                            ui.add_space(Space::SM);
                        });

                        all = footer(ui, width, cx.model.mac, tokens);
                    });
            });

        if all {
            actions.push(ChromeAction::Run(Action::QuickSwitcher));
            return;
        }
        if let Some(index) = chosen {
            if frame.active != Some(index) {
                actions.push(ChromeAction::Switch(index));
            }
            return;
        }
        let outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p) && !button.contains(p))
        });
        if !outside {
            self.popover = Some(pop);
        }
    }

    /// One row of the popover: glyph, name, branch, and the status word
    /// when it asks for the user, else the shortcut. Returns whether it was
    /// clicked.
    fn overflow_row(ui: &mut egui::Ui, frame: &Frame, width: f32, index: usize, selected: bool) -> bool {
        let ctx = &frame.ctx;
        let tokens = frame.cx.tokens;
        let ws = &frame.cx.model.workspaces[index];
        let (outer, _) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::hover());
        let rect = outer.shrink2(vec2(Space::SM, 0.0));
        let id = egui::Id::unique(("boo.header.workspace_overflow.row", ws.id));
        let response = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let painter = ui.painter();
        if selected {
            painter.rect_filled(rect, Radius::CONTROL, tokens.accent.gamma_multiply(WASH));
        } else if response.hovered() {
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover);
        }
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
        let kind = if frame.active == Some(index) { Type::ControlStrong } else { Type::Control };
        let name = line(painter, ctx, &ws.name, kind, tokens.text, room.min(NAME_MAX));
        let name_w = name.size().x;
        painter.galley(pos2(left, cap_top(&name, kind.size(), mid)), name, tokens.text);
        if let Some(branch) = &ws.branch {
            let room = room - name_w - Space::SM;
            if room > 24.0 {
                let galley = line(painter, ctx, branch, Type::MonoCaption, tokens.text_faint, room);
                let at = pos2(left + name_w + Space::SM, cap_top(&galley, Type::MonoCaption.size(), mid));
                painter.galley(at, galley, tokens.text_faint);
            }
        }
        response.clicked()
    }
}

/// The popover's filter field: a search icon and a frameless text edit on a
/// subtle well. Takes focus the frame the popover opens.
fn filter_field(ui: &mut egui::Ui, pop: &mut Popover, width: f32, tokens: &Tokens) {
    let (outer, _) = ui.allocate_exact_size(vec2(width, HEIGHT + 2.0 * Space::SM), Sense::hover());
    let field = outer.shrink(Space::SM);
    let painter = ui.painter();
    painter.rect_filled(field, Radius::CONTROL, tokens.theme.subtle_fill);
    painter.rect_stroke(field, Radius::CONTROL, Stroke::new(1.0, tokens.border), StrokeKind::Inside);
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
    painter.hline(foot.x_range(), foot.top(), Stroke::new(1.0, tokens.border));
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
