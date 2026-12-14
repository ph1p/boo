use super::*;

impl Picker {
    pub(super) fn search_field(&mut self, ui: &mut Ui, theme: &Theme) -> Option<Event> {
        let (rect, _) = ui.allocate_exact_size(vec2(self.width, SEARCH_HEIGHT), Sense::hover());
        let icon_x = rect.left() + Space::LG + IconSize::LARGE / 2.0;
        paint_icon(ui.painter(), pos2(icon_x, rect.center().y), Icon::Search, IconSize::LARGE, theme.text_tertiary);
        let left = icon_x + IconSize::LARGE / 2.0 + Space::MD;
        let field_rect = Rect::from_min_max(pos2(left, rect.top()), pos2(rect.right() - Space::LG, rect.bottom()));
        let font = Type::Headline.font();
        let hint = egui::RichText::new(&self.placeholder).font(Type::Headline.font()).color(theme.text_tertiary);
        let response = ui.put(
            field_rect,
            egui::TextEdit::singleline(&mut self.query)
                .id_salt(self.id.with("field"))
                .frame(egui::Frame::NONE)
                .font(font)
                .text_color(theme.text)
                .hint_text(hint)
                .margin(vec2(0.0, 0.0))
                .align(egui::Align2::LEFT_CENTER)
                .desired_width(field_rect.width()),
        );
        self.field = Some(response.id);
        // Clicks elsewhere in the card must not leave the field.
        if self.focus || !response.has_focus() {
            response.request_focus();
            self.focus = false;
        }
        if response.changed() {
            self.refilter();
            return self.selected_index().map(Event::Select);
        }
        None
    }

    pub(super) fn list(&mut self, ui: &mut Ui, theme: &Theme) -> Option<Event> {
        let width = self.width;
        if self.hits.is_empty() {
            empty_state(ui, theme, width, if self.loading { "Loading\u{2026}" } else { &self.empty }, self.loading);
            return None;
        }
        let total = *self.tops.last().unwrap_or(&0.0);
        let max_height = VISIBLE_ROWS * ROW_HEIGHT;
        let view = total.min(max_height);
        let pad = Space::SM;
        if self.reveal {
            if let Some(row) = self.row_of(self.selected) {
                // The header above the first item of a section comes along.
                let top = if row > 0 && matches!(self.rows[row - 1], Row::Header(_)) {
                    self.tops[row - 1]
                } else {
                    self.tops[row]
                };
                let bottom = self.tops[row] + ROW_HEIGHT;
                if top < self.scroll {
                    self.scroll = top;
                } else if bottom > self.scroll + view {
                    self.scroll = bottom - view;
                }
            }
        }
        let mut area = egui::ScrollArea::vertical()
            .id_salt(self.id.with("list"))
            .max_height(view + 2.0 * pad)
            .auto_shrink([false, true]);
        if self.reveal {
            area = area.vertical_scroll_offset(self.scroll);
            self.reveal = false;
        }
        let pointer_moved = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
        let alt_held = ui.input(|i| i.modifiers.command);
        let mut event = None;
        let output = area.show_viewport(ui, |ui, viewport| {
            ui.set_height(total + 2.0 * pad);
            let origin = ui.max_rect().min + vec2(0.0, pad);
            let range = self.visible((viewport.min.y - pad).max(0.0), viewport.height());
            for r in range {
                let rect = Rect::from_min_size(
                    origin + vec2(pad, self.tops[r]),
                    vec2(ui.max_rect().width() - 2.0 * pad, self.rows[r].height()),
                );
                match &self.rows[r] {
                    Row::Header(name) => header(ui, theme, rect, name),
                    Row::Item(h) => {
                        let h = *h;
                        let response = ui.interact(rect, self.id.with(("row", h)), Sense::click());
                        if response.hovered() && pointer_moved && self.selected != h {
                            self.selected = h;
                            event = Some(Event::Select(self.hits[h].item));
                        }
                        let hit = &self.hits[h];
                        row(ui, theme, rect, &self.items[hit.item], hit, h == self.selected, response.hovered());
                        if response.clicked() {
                            self.selected = h;
                            event = Some(Event::Pick { item: hit.item, alt: alt_held });
                        }
                    }
                }
            }
        });
        self.scroll = output.state.clamped_offset().y;
        event
    }

    pub(super) fn footer(&self, ui: &mut Ui, theme: &Theme) {
        let (rect, _) = ui.allocate_exact_size(vec2(self.width, FOOTER_HEIGHT), Sense::hover());
        let painter = ui.painter_at(rect);
        let mid = rect.center().y;
        let mut right = rect.right() - Space::LG;
        for hint in self.hints.iter().rev() {
            let label = painter.layout_no_wrap(hint.label.clone(), Type::Caption.font(), theme.text_tertiary);
            right -= label.size().x;
            painter.galley(pos2(right, mid - label.size().y / 2.0), label, theme.text_tertiary);
            right -= Space::XS;
            for cap in keycaps(&hint.keys).iter().rev() {
                right = keycap(&painter, theme, right, mid, cap) - Space::XXS;
            }
            right -= Space::LG - Space::XXS;
        }
        // The status takes what the hints leave, cut short with an ellipsis.
        let left = rect.left() + Space::LG;
        let room = right + Space::XXS - Space::MD - left;
        if !self.status.is_empty() && room > Space::XL {
            let galley = crate::ui::truncated(&painter, &self.status, Type::Caption.font(), theme.text_tertiary, room);
            painter.galley(pos2(left, mid - galley.size().y / 2.0), galley, theme.text_tertiary);
        }
    }
}

pub(super) fn separator(ui: &mut Ui, theme: &Theme) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0, theme.separator));
}

pub(super) fn header(ui: &Ui, theme: &Theme, rect: Rect, name: &str) {
    let text = if Type::Section.uppercase() { name.to_uppercase() } else { name.to_string() };
    let galley = ui.painter().layout_no_wrap(text, Type::Section.font(), theme.text_tertiary);
    let pos = pos2(rect.left() + Space::MD, rect.bottom() - Space::XS - galley.size().y);
    ui.painter().galley(pos, galley, theme.text_tertiary);
}

/// Text with the chars at `indices` in the accent color.
pub(super) fn highlighted(
    job: &mut LayoutJob,
    text: &str,
    indices: &[usize],
    ty: Type,
    color: Color32,
    accent: Color32,
) {
    if indices.is_empty() {
        job.append(text, 0.0, ty.format(color));
        return;
    }
    // Runs of one color, not one section per char.
    let mut run = String::new();
    let mut run_hit = false;
    for (i, c) in text.chars().enumerate() {
        let hit = indices.contains(&i);
        if hit != run_hit && !run.is_empty() {
            job.append(&run, 0.0, ty.format(if run_hit { accent } else { color }));
            run.clear();
        }
        run_hit = hit;
        run.push(c);
    }
    if !run.is_empty() {
        job.append(&run, 0.0, ty.format(if run_hit { accent } else { color }));
    }
}

pub(super) fn row(ui: &Ui, theme: &Theme, rect: Rect, item: &Item, hit: &Hit, selected: bool, hovered: bool) {
    let mut painter = ui.painter_at(rect);
    if selected {
        painter.rect_filled(rect, Radius::CONTROL, theme.tab_active);
    } else if hovered {
        painter.rect_filled(rect, Radius::CONTROL, theme.row_hover);
    }
    if item.disabled {
        painter.set_opacity(DISABLED_OPACITY);
    }
    let mid = rect.center().y;
    let mut left = rect.left() + Space::MD;
    if let Some(color) = item.dot {
        painter.circle_filled(pos2(left + IconSize::STANDARD / 2.0, mid), Size::DOT / 2.0, color);
        left += IconSize::STANDARD + Space::MD;
    } else if let Some(icon) = item.icon {
        let color = item.tint.unwrap_or(if selected { theme.text } else { theme.text_secondary });
        paint_icon(&painter, pos2(left + IconSize::STANDARD / 2.0, mid), icon, IconSize::STANDARD, color);
        left += IconSize::STANDARD + Space::MD;
    }

    // Right to left: keycaps, then the detail.
    let mut right = rect.right() - Space::MD;
    for cap in item.keys.iter().rev() {
        right = keycap(&painter, theme, right, mid, cap) - Space::XXS;
    }
    if !item.keys.is_empty() {
        right -= Space::SM;
    }
    if !item.detail.is_empty() {
        let color = item.detail_tint.unwrap_or(theme.text_tertiary);
        let galley = painter.layout_no_wrap(item.detail.clone(), Type::Caption.font(), color);
        right -= galley.size().x;
        painter.galley(pos2(right, mid - galley.size().y / 2.0), galley, color);
        if item.detail_tint.is_some() {
            right -= Space::ICON_GAP + Size::DOT / 4.0;
            painter.circle_filled(pos2(right, mid), Size::DOT / 4.0, color);
            right -= Size::DOT / 4.0;
        }
        right -= Space::LG;
    }

    let accent = theme.accent;
    let mut job = LayoutJob::default();
    // One line: a multi-line command shows its first line and an ellipsis.
    let (title, more) = match item.title.split_once('\n') {
        Some((first, _)) => (first, true),
        None => (item.title.as_str(), false),
    };
    highlighted(&mut job, title, &hit.title, Type::Body, theme.text, accent);
    if more {
        job.append(" \u{2026}", 0.0, Type::Body.format(theme.text_tertiary));
    }
    if !item.subtitle.is_empty() {
        job.append("  ", 0.0, Type::Caption.format(theme.text_tertiary));
        highlighted(&mut job, &item.subtitle, &hit.subtitle, Type::Caption, theme.text_tertiary, accent);
    }
    job.wrap.max_width = (right - left).max(0.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = painter.layout_job(job);
    let clip = Rect::from_min_max(pos2(left, rect.top()), pos2(right.max(left), rect.bottom()));
    painter.with_clip_rect(clip).galley(pos2(left, mid - galley.size().y / 2.0), galley, theme.text);
}

/// One keycap ending at `right`; returns its left edge.
pub(super) fn keycap(painter: &egui::Painter, theme: &Theme, right: f32, mid: f32, text: &str) -> f32 {
    let galley = painter.layout_no_wrap(text.to_string(), Type::Caption.font(), theme.text_secondary);
    let height = Type::Caption.size() + Space::SM;
    let width = (galley.size().x + Space::SM * 2.0 - Space::XXS).max(height);
    let rect = Rect::from_min_max(pos2(right - width, mid - height / 2.0), pos2(right, mid + height / 2.0));
    painter.rect(rect, Radius::SM, theme.subtle_fill, Stroke::new(1.0, theme.separator), egui::StrokeKind::Inside);
    painter.galley(rect.center() - galley.size() / 2.0, galley, theme.text_secondary);
    rect.left()
}

pub(super) fn empty_state(ui: &mut Ui, theme: &Theme, width: f32, text: &str, loading: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 3.0 * ROW_HEIGHT), Sense::hover());
    let painter = ui.painter_at(rect);
    let icon = if loading { Icon::Loader } else { Icon::Search };
    let center = rect.center();
    paint_icon(&painter, pos2(center.x, center.y - Space::MD), icon, IconSize::LARGE, theme.text_tertiary);
    painter.text(
        pos2(center.x, center.y + Space::MD + Space::XS),
        Align2::CENTER_CENTER,
        text,
        Type::Body.font(),
        theme.text_tertiary,
    );
}

pub(super) fn preview_box(ui: &mut Ui, theme: &Theme, text: &str) {
    let lines: Vec<&str> = text.lines().take(PREVIEW_LINES).collect();
    let line_height = Type::MonoCaption.size() + Space::XS;
    let height = lines.len().max(1) as f32 * line_height + 2.0 * Space::MD;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect.shrink(Space::XS), Radius::INNER, theme.subtle_fill);
    for (i, line) in lines.iter().enumerate() {
        let pos = pos2(rect.left() + Space::LG, rect.top() + Space::MD + i as f32 * line_height);
        let galley = painter.layout_no_wrap(line.to_string(), Type::MonoCaption.font(), theme.text_secondary);
        painter.galley(pos, galley, theme.text_secondary);
    }
}
