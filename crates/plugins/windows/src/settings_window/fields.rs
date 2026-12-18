use super::*;

impl SettingsWindow {
    /// One form row for an app or plugin-scoped field: the control, a reset
    /// button while the value differs from the default, and the badges.
    pub(super) fn field(&mut self, g: &mut form::Group, host: &mut dyn Host, field: &Field) {
        let value = field.read(host);
        let id = format!("{:?}.{}", field.scope, field.key);
        let modified = field.is_modified(&value);
        let theme = g.theme().clone();
        let home = self.pages.home();
        let mut new: Option<Value> = None;
        let mac = cfg!(target_os = "macos");
        if matches!(field.kind, Kind::Font { .. }) {
            self.load_fonts(host);
        }
        // The text being typed, not the stored one, decides the error line.
        let live = match self.editing.get(&id) {
            Some(text) => text.clone(),
            None => value.as_str().unwrap_or_default().to_string(),
        };
        let problem = field
            .problem(&live, &home)
            .or_else(|| matches!(field.kind, Kind::Hotkey { .. }).then(|| shortcuts::problem(&id)).flatten());
        let row = form::Row {
            label: field.label,
            help: field.help,
            modified,
            restart: field.restart,
            problem: problem.as_deref(),
            ..form::Row::default()
        };
        g.row_with(row, |ui| {
            let width = control_width(ui);
            match field.kind {
                Kind::Bool(_) => {
                    let mut on = value.as_bool().unwrap_or(false);
                    if form::switch(ui, &mut on, field.label).changed() {
                        new = Some(Value::Bool(on));
                    }
                }
                Kind::IntChoice { options, .. } => {
                    let current = value.as_i64().unwrap_or_default();
                    let items = options.iter().map(|(raw, name)| (Value::from(*raw), *name, *raw == current));
                    new = choice(ui, &id, width, items).or(new.take());
                }
                Kind::StrChoice { options, .. } => {
                    let current = value.as_str().unwrap_or_default();
                    let items = options.iter().map(|(raw, name)| (Value::from(*raw), *name, *raw == current));
                    new = choice(ui, &id, width, items).or(new.take());
                }
                Kind::Int { min, max, .. } => {
                    let mut v = value.as_i64().unwrap_or_default();
                    let response = if field.slider {
                        let mut f = v as f64;
                        let suffix = unit_suffix(field.unit);
                        let slider = Slider::new(&mut f, min as f64..=max as f64)
                            .step(1.0)
                            .width(width)
                            .format(|v| format!("{v:.0}{suffix}"));
                        let response = ui.add(slider);
                        v = f.round() as i64;
                        response
                    } else {
                        ui.add(egui::DragValue::new(&mut v).range(min..=max).suffix(unit_suffix(field.unit)))
                    };
                    if settings_pages::named(response, field.label).changed() {
                        new = Some(Value::from(v));
                    }
                }
                Kind::Size { min, max, .. } => {
                    let mut v = value.as_f64().unwrap_or_default();
                    let percent = field.unit == "%" && max <= 1.0;
                    let response = if field.slider {
                        let fine = max <= 1.0;
                        let suffix = unit_suffix(field.unit);
                        let slider = Slider::new(&mut v, min..=max)
                            .step(if fine { 0.01 } else { 0.5 })
                            .width(width)
                            .format(|v| match (percent, fine) {
                                (true, _) => format_percent(v, 0..=0),
                                (false, true) => format!("{v:.2}{suffix}"),
                                (false, false) => format!("{v:.1}{suffix}"),
                            });
                        ui.add(slider)
                    } else {
                        let speed = if max <= 1.0 { 0.01 } else { 0.25 };
                        let decimals = if max <= 1.0 { 2 } else { 1 };
                        let mut drag =
                            egui::DragValue::new(&mut v).range(min..=max).speed(speed).max_decimals(decimals);
                        drag = if percent {
                            drag.custom_formatter(format_percent).custom_parser(parse_percent)
                        } else {
                            drag.suffix(unit_suffix(field.unit))
                        };
                        ui.add(drag)
                    };
                    if settings_pages::named(response, field.label).changed() {
                        new = Some(Value::from(v));
                    }
                }
                Kind::Text { placeholder, .. } => {
                    let shown = value.as_str().unwrap_or_default().to_string();
                    if let Some(text) = self.text_edit(ui, &theme, &id, shown, placeholder, width, false) {
                        new = Some(Value::from(text));
                    }
                }
                Kind::Hotkey { .. } => {
                    let shown = value.as_str().unwrap_or_default();
                    let text = if shown.is_empty() {
                        shortcuts::NOT_SET.to_string()
                    } else {
                        shortcuts::hotkey_label(shown, mac)
                    };
                    match shortcuts::record_cell(ui, &theme, &id, &text, Rule::Hotkey, mac) {
                        Some(Capture::Chord(spec)) => new = Some(Value::from(spec)),
                        Some(Capture::Unbind) => new = Some(Value::from("")),
                        _ => {}
                    }
                }
                Kind::Regex { placeholder, .. } => {
                    let shown = value.as_str().unwrap_or_default().to_string();
                    let invalid = problem.is_some();
                    if let Some(text) = self.text_edit(ui, &theme, &id, shown, placeholder, width, invalid) {
                        new = Some(Value::from(text));
                    }
                }
                Kind::Path { placeholder, folder, .. } => {
                    let shown = value.as_str().unwrap_or_default().to_string();
                    if ui.add(Button::secondary("Browse\u{2026}").size(ButtonSize::Sm)).clicked() {
                        let title = if folder { "Choose Folder" } else { "Choose File" };
                        let mut pick = if folder { FilePick::folder(title) } else { FilePick::file(title) };
                        let start = model::expand_home(&live, &home);
                        if let Some(dir) =
                            if folder { Some(start.clone()) } else { start.parent().map(|p| p.to_path_buf()) }
                                .filter(|p| p.is_dir())
                        {
                            pick = pick.directory(dir);
                        }
                        if let Some(path) = host.pick_path(pick) {
                            self.editing.remove(&id);
                            new = Some(Value::from(path.to_string_lossy().into_owned()));
                        }
                    }
                    let invalid = problem.is_some();
                    let edit_width = (width - BROWSE_WIDTH - Space::XS).max(80.0);
                    if let Some(text) = self.text_edit(ui, &theme, &id, shown, placeholder, edit_width, invalid) {
                        new = Some(Value::from(text));
                    }
                }
                Kind::Font { placeholder, .. } => {
                    let shown = value.as_str().unwrap_or_default().to_string();
                    new = self.font_edit(ui, &theme, &id, shown, placeholder, width).or(new.take());
                }
            }
        });
        if g.take_reset() {
            new = Some(field.default_value());
            self.editing.remove(&id);
        }
        if let Some(value) = new {
            field.write(host, value);
        }
    }

    /// The installed families, asked of the host the first time a font field shows.
    pub(super) fn load_fonts(&mut self, host: &mut dyn Host) {
        if self.fonts_loaded {
            return;
        }
        self.fonts_loaded = true;
        let reply = host.control("list_fonts", boo_plugin::serde_json::json!({}));
        if let Some(list) = reply.get("fonts").and_then(Value::as_array) {
            self.fonts = list.iter().filter_map(|f| f.as_str().map(str::to_string)).collect();
        }
    }

    /// A family box: the text box, and while it is edited a dropdown of the
    /// installed families that match what was typed. Up and Down move the
    /// highlight, Enter or a click takes a family, Escape closes the list.
    pub(super) fn font_edit(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        id: &str,
        stored: String,
        placeholder: &str,
        width: f32,
    ) -> Option<Value> {
        let query = self.editing.get(id).cloned().unwrap_or_else(|| stored.clone());
        // Pressing a suggestion takes focus from the box first: keep the
        // list up until the click has landed.
        let holding =
            self.font_hold.as_deref() == Some(id) && ui.input(|i| i.pointer.any_down() || i.pointer.any_released());
        let showing = self.editing.contains_key(id) || holding;
        let state_id = egui::Id::unique(("boo.font_picker", id));
        let mut state = ui.data(|d| d.get_temp::<FontPick>(state_id)).unwrap_or_default();
        if state.query != query {
            state = FontPick { query: query.clone(), ..FontPick::default() };
        }
        let suggestions: Vec<String> = if showing && !state.dismissed && !self.fonts.is_empty() {
            model::font_suggestions(&self.fonts, &query, FONT_SUGGESTIONS).into_iter().map(str::to_string).collect()
        } else {
            Vec::new()
        };
        let mut picked: Option<String> = None;
        let mut moved = false;
        if !suggestions.is_empty() && self.editing.contains_key(id) {
            use egui::{Key, Modifiers};
            let (down, up, enter, escape) = ui.input_mut(|i| {
                (
                    i.consume_key(Modifiers::NONE, Key::ArrowDown),
                    i.consume_key(Modifiers::NONE, Key::ArrowUp),
                    i.consume_key(Modifiers::NONE, Key::Enter),
                    i.consume_key(Modifiers::NONE, Key::Escape),
                )
            });
            let last = suggestions.len() - 1;
            if down {
                state.cursor = (state.cursor + 1).min(last);
            }
            if up {
                state.cursor = state.cursor.saturating_sub(1);
            }
            moved = down || up;
            if enter {
                picked = suggestions.get(state.cursor.min(last)).cloned();
            }
            if escape {
                state.dismissed = true;
            }
        }
        let mut new = None;
        ui.vertical(|ui| {
            if let Some(text) = self.text_edit(ui, theme, id, stored, placeholder, width, false) {
                new = Some(Value::from(text));
            }
            let field = ui.min_rect();
            // The combo box button: every installed family in a native menu.
            let button = chevron_box(field);
            let menu_id = state_id.with("menu");
            let response = ui.interact(button, menu_id, egui::Sense::click());
            paint_chevron_box(ui.painter(), button, theme, !self.fonts.is_empty());
            if response.clicked() && !self.fonts.is_empty() {
                let mut menu = ActionMenu::new();
                for (i, name) in self.fonts.iter().enumerate() {
                    menu.add(MenuItem::new("", name.clone()).checked(*name == query), i);
                }
                menu.show_for(ui.ctx(), menu_id, &response);
                state.dismissed = true;
            }
            if let Some(i) = ActionMenu::<usize>::take(ui.ctx(), menu_id) {
                picked = self.fonts.get(i).cloned();
            }
            if suggestions.is_empty() || state.dismissed {
                return;
            }
            if let Some(name) =
                font_dropdown(ui, state_id, field, &suggestions, state.cursor.min(suggestions.len() - 1), moved)
            {
                picked = Some(name);
            }
        });
        if let Some(name) = picked {
            new = Some(Value::from(name));
            self.editing.remove(id);
            state.dismissed = true;
        }
        ui.data_mut(|d| d.insert_temp(state_id, state));
        self.font_hold = showing.then(|| id.to_string());
        new
    }

    /// A text box over a buffer, so the setting (and its file) is written
    /// once when editing ends, not on every keystroke. Returns the text to
    /// store.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn text_edit(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        id: &str,
        stored: String,
        placeholder: &str,
        width: f32,
        invalid: bool,
    ) -> Option<String> {
        let mut text = self.editing.get(id).cloned().unwrap_or(stored.clone());
        let edit = egui::TextEdit::singleline(&mut text)
            .hint_text(placeholder)
            .desired_width(width)
            .margin(Space::margin_xy(Space::SM, Space::XS));
        let response = ui.add(edit);
        if invalid {
            let radius = Radius::corners(Radius::CONTROL);
            let stroke = egui::Stroke::new(1.0, theme.error);
            ui.painter().rect_stroke(response.rect, radius, stroke, egui::StrokeKind::Inside);
        }
        if response.changed() || response.has_focus() {
            self.editing.insert(id.to_string(), text.clone());
        }
        if response.lost_focus() {
            self.editing.remove(id);
            return (text != stored).then_some(text);
        }
        None
    }

    pub(super) fn plugin_field(
        &mut self,
        g: &mut form::Group,
        host: &mut dyn Host,
        plugin: &str,
        field: &SettingField,
    ) {
        let value = plugin_value(host, plugin, field);
        let id = format!("plugin.{plugin}.{}", field.key);
        let theme = g.theme().clone();
        let default = field.default_value();
        let modified = match (value.as_f64(), default.as_f64()) {
            (Some(a), Some(b)) if value.is_number() => (a - b).abs() > 1e-9,
            _ => value != default,
        };
        let mut new: Option<Value> = None;
        let row = form::Row { label: field.label, help: field.help, modified, ..form::Row::default() };
        g.row_with(row, |ui| {
            let width = control_width(ui);
            match &field.kind {
                FieldKind::Bool { .. } => {
                    let mut on = value.as_bool().unwrap_or(false);
                    if form::switch(ui, &mut on, field.label).changed() {
                        new = Some(Value::Bool(on));
                    }
                }
                FieldKind::Text { placeholder, .. } => {
                    let shown = value.as_str().unwrap_or_default().to_string();
                    if let Some(text) = self.text_edit(ui, &theme, &id, shown, placeholder, width, false) {
                        new = Some(Value::from(text));
                    }
                }
                FieldKind::Number { min, max, step, .. } => {
                    let mut v = value.as_f64().unwrap_or_default();
                    let speed = if *step > 0.0 { *step } else { 1.0 };
                    if settings_pages::named(
                        ui.add(egui::DragValue::new(&mut v).range(*min..=*max).speed(speed)),
                        field.label,
                    )
                    .changed()
                    {
                        if *step > 0.0 {
                            v = ((v - min) / step).round() * step + min;
                        }
                        new = Some(Value::from(v.clamp(*min, *max)));
                    }
                }
                FieldKind::Choice { options, .. } => {
                    let current = value.as_str().unwrap_or_default();
                    new = choice(ui, &id, width, options.iter().map(|o| (Value::from(*o), *o, *o == current)))
                        .or(new.take());
                }
            }
        });
        if g.take_reset() {
            new = Some(default.clone());
            self.editing.remove(&id);
        }
        if let Some(value) = new {
            host.set_plugin_setting(plugin, field.key, value);
        }
    }
}

/// The width of a Browse button, with its gap.
pub(super) const BROWSE_WIDTH: f32 = 76.0;

/// The width of a row's control, from the room its slot has: it grows with
/// the window between 160 and 280 points. The reset button's slot is left
/// out.
pub(super) fn control_width(ui: &egui::Ui) -> f32 {
    // Never wider than the slot left of the reset column, or the reset
    // button would spill over the label.
    (ui.available_width() - form::RESET_COLUMN).clamp(0.0, 280.0)
}

/// A unit as it follows a number: " pt", or nothing.
pub(super) fn unit_suffix(unit: &str) -> String {
    if unit.is_empty() || unit == "%" {
        String::new()
    } else {
        format!(" {unit}")
    }
}

/// A fraction shown as a percentage.
pub(super) fn format_percent(v: f64, _decimals: std::ops::RangeInclusive<usize>) -> String {
    format!("{:.0}%", v * 100.0)
}

pub(super) fn parse_percent(text: &str) -> Option<f64> {
    text.trim().trim_end_matches('%').trim().parse::<f64>().ok().map(|v| v / 100.0)
}

/// A pop-up button over `options` (value, label, selected), with a native
/// menu; the value picked.
pub(super) fn choice<'a>(
    ui: &mut egui::Ui,
    id: &str,
    width: f32,
    options: impl Iterator<Item = (Value, &'a str, bool)> + Clone,
) -> Option<Value> {
    let mut current = options.clone().find(|(_, _, selected)| *selected).map_or(Value::Null, |(value, _, _)| value);
    let select = Select::new(id, &mut current).options(options.map(|(value, label, _)| (value, label))).hairline();
    ui.add(select.width(width)).changed().then_some(current)
}

/// How many matching families a font field suggests.
pub(super) const FONT_SUGGESTIONS: usize = 50;

/// The keyboard and dismissal state of one family dropdown.
#[derive(Clone, Default)]
pub(super) struct FontPick {
    /// The text the state belongs to: typing starts it over.
    query: String,
    /// The highlighted row.
    cursor: usize,
    /// Escape or a pick closed the list for this text.
    dismissed: bool,
}

/// The rows the dropdown shows before it scrolls.
pub(super) const FONT_ROWS: f32 = 8.0;

/// A floating list of `names` under the text box `field`: full-width rows
/// with the hover fill, scrolling past [`FONT_ROWS`]. Returns the family
/// clicked. `cursor` is the keyboard highlight; `moved` scrolls it into view.
pub(super) fn font_dropdown(
    ui: &mut egui::Ui,
    id: egui::Id,
    field: Rect,
    names: &[String],
    cursor: usize,
    moved: bool,
) -> Option<String> {
    let theme = Theme::of(ui.ctx());
    let margin = Space::XS;
    let mut picked = None;
    egui::Area::new(id.with("list"))
        .order(egui::Order::Foreground)
        .fixed_pos(field.left_bottom() + vec2(0.0, Space::XXS))
        .constrain(true)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(theme.floating)
                .stroke(egui::Stroke::new(1.0, theme.border))
                .corner_radius(Radius::corners(Radius::ISLAND))
                .shadow(ui.ctx().global_style().visuals.popup_shadow)
                .inner_margin(Space::margin(margin))
                .show(ui, |ui| {
                    let width = (field.width() - 2.0 * margin).max(Size::ROW);
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    egui::ScrollArea::vertical().max_height(FONT_ROWS * Size::ROW).auto_shrink([false, true]).show(
                        ui,
                        |ui| {
                            for (index, name) in names.iter().enumerate() {
                                let (rect, response) =
                                    ui.allocate_exact_size(vec2(width, Size::ROW), egui::Sense::click());
                                if response.hovered() || index == cursor {
                                    ui.painter().rect_filled(
                                        rect,
                                        egui::CornerRadius::same(Radius::CONTROL as u8),
                                        theme.hover_fill,
                                    );
                                }
                                if moved && index == cursor {
                                    ui.scroll_to_rect(rect, None);
                                }
                                ui.painter().text(
                                    rect.left_center() + vec2(Space::MD, 0.0),
                                    egui::Align2::LEFT_CENTER,
                                    name,
                                    Type::Body.font(),
                                    theme.text,
                                );
                                if response.clicked() {
                                    picked = Some(name.clone());
                                }
                            }
                        },
                    );
                });
        });
    picked
}
