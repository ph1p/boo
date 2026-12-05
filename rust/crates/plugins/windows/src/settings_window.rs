//! The settings window: its own OS window with a sidebar of sections and a
//! page of grouped form rows each, like a macOS preferences window.
//! App settings go through `Host::app_setting`, plugin settings through
//! `Host::plugin_setting`, with the defaults `AppSettings` uses.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use boo_core::status_layout::{self, Arrangement};
use boo_plugin::egui::{self, vec2, Rect};
use boo_plugin::serde_json::Value;
use boo_plugin::style::{Button, ButtonSize, Icon, Radius, Select, Size, Space, Type};
use boo_plugin::{
    Command, FieldKind, FilePick, Host, Manifest, NativeFrame, NativeWindow, PluginContext, SettingField, Theme,
    ThemePreview, Window,
};

use crate::form;
use crate::settings_model::{self as model, Field, Kind, Section};
use crate::settings_pages;
use crate::shortcuts::{self, Capture, Rule};
use crate::theme_cards;
use crate::themes::{self, ThemeName};

pub const ID: &str = "settings";

/// The section the next opening shows, set by [`open_at`].
static PENDING: Mutex<Option<Section>> = Mutex::new(None);

/// Opens the settings window at `section`.
pub fn open_at(host: &mut dyn Host, section: Section) {
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(section);
    host.open_window(ID);
}

fn take_pending() -> Option<Section> {
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// A plugin setting as its field reads it: the stored value coerced to the
/// field's kind, else the field's default.
pub fn plugin_value(host: &dyn Host, plugin: &str, field: &SettingField) -> Value {
    let stored = host.plugin_setting(plugin, field.key).filter(|v| !v.is_null());
    let Some(stored) = stored else { return field.default_value() };
    match &field.kind {
        FieldKind::Bool { default } => Value::Bool(model::as_bool(&stored).unwrap_or(*default)),
        FieldKind::Text { default, .. } => match stored {
            Value::String(s) => Value::String(s),
            Value::Number(n) => Value::from(n.to_string()),
            _ => Value::from(*default),
        },
        FieldKind::Number { default, min, max, .. } => {
            let v = stored.as_f64().or_else(|| stored.as_str().and_then(|s| s.trim().parse().ok()));
            Value::from(v.map_or(*default, |v| v.clamp(*min, *max)))
        }
        FieldKind::Choice { default, options } => {
            let v = stored.as_str().filter(|s| options.contains(s)).unwrap_or(default);
            Value::from(v)
        }
    }
}

/// The sidebar: Swift's section groups, in its order.
const SIDEBAR: &[(&str, &[Section])] = &[
    ("General", &[Section::General, Section::Notifications, Section::Permissions]),
    ("Keyboard", &[Section::Shortcuts]),
    ("Terminal", &[Section::Terminal, Section::Profiles, Section::Rules, Section::Recordings]),
    ("Appearance", &[Section::Theme, Section::Fonts, Section::Layout, Section::StatusBar]),
    ("Apps", &[Section::Editor, Section::Browser]),
    ("Plugins", &[Section::Agents, Section::Plugins]),
];
/// The sidebar island's width.
const SIDEBAR_WIDTH: f32 = 200.0;
/// The size Settings opens at, and the smallest it gets.
pub const SIZE: [f32; 2] = [720.0, 520.0];
pub const MIN_SIZE: [f32; 2] = [620.0, 400.0];

#[derive(Default)]
pub struct SettingsWindow {
    section: Option<Section>,
    query: String,
    focus: bool,
    themes: Vec<ThemeName>,
    /// The terminal colors of each theme, by name, for its card.
    previews: HashMap<String, ThemePreview>,
    commands: Vec<Command>,
    plugins: Vec<Manifest>,
    /// Text fields being edited, by key; written when they lose focus.
    editing: HashMap<String, String>,
    /// Installed font families, asked of the host once (empty when it cannot list them).
    fonts: Vec<String>,
    fonts_loaded: bool,
    /// The font field whose suggestions stay up while the pointer is down on one.
    font_hold: Option<String>,
    /// Plugin groups folded on the Plugins page, by plugin id.
    folded: HashSet<String>,
    /// The pages that keep their own state (profiles, rules, recordings...).
    pages: settings_pages::Pages,
}

impl SettingsWindow {
    /// The pages with their own state, for tests and snapshots.
    pub fn pages_mut(&mut self) -> &mut settings_pages::Pages {
        &mut self.pages
    }

    fn section(&self) -> Section {
        self.section.unwrap_or(Section::General)
    }

    fn refresh(&mut self, host: &dyn Host) {
        self.refresh_themes(host);
        self.commands = host.commands();
        let mut plugins = host.plugins();
        plugins.sort_by(|a, b| a.order.cmp(&b.order).then(a.name.cmp(b.name)));
        self.plugins = plugins;
        self.pages.refresh(host);
    }

    /// The theme list and each theme's card colors.
    fn refresh_themes(&mut self, host: &dyn Host) {
        self.themes = themes::list(host);
        self.previews = self
            .themes
            .iter()
            .map(|t| (t.name.clone(), host.theme_preview(&t.name).unwrap_or_else(|| ThemePreview::fallback(t.dark))))
            .collect();
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, theme: &Theme) {
        let search = form::search(ui, theme, &mut self.query, "Search");
        if self.focus {
            search.request_focus();
            self.focus = false;
        }
        ui.add_space(Space::XS);
        egui::ScrollArea::vertical().id_salt("boo.windows.settings.sidebar").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            for (heading, sections) in SIDEBAR {
                form::sidebar_heading(ui, theme, heading);
                for &section in *sections {
                    let selected = self.query.trim().is_empty() && self.section() == section;
                    if form::sidebar_row(ui, theme, section.icon(), section.title(), selected).clicked() {
                        self.section = Some(section);
                        self.query.clear();
                    }
                }
            }
        });
    }

    fn page(&mut self, ui: &mut egui::Ui, theme: &Theme, host: &mut dyn Host) {
        if !self.query.trim().is_empty() {
            form::page_title(ui, theme, "Search Results");
            self.search_results(ui, theme, host);
            return;
        }
        let section = self.section();
        form::page_title(ui, theme, section.title());
        if section == Section::Plugins {
            self.plugin_list(ui, theme, host);
        }
        // The theme cards come right after Appearance Mode, the first group,
        // which decides what a card picks.
        for (i, group) in section.groups().iter().enumerate() {
            if section == Section::Theme && i == 1 {
                self.theme_cards(ui, theme, host);
                self.custom_themes(ui, theme, host);
            }
            form::group(ui, theme, group.title, |g| {
                for field in group.fields {
                    self.field(g, host, field);
                }
            });
        }
        let home = self.pages.home();
        match section {
            Section::Shortcuts => self.shortcut_list(ui, theme, host, ""),
            Section::General => self.settings_file(ui, theme, host, &home),
            Section::Permissions => self.pages.permissions.show(ui, theme, host, &home),
            Section::Profiles => self.pages.profiles.show(ui, theme, host),
            Section::Rules => self.pages.rules.show(ui, theme, host),
            Section::Recordings => self.pages.recordings.show(ui, theme, host, &home),
            Section::StatusBar => {
                status_bar_layout(ui, theme, host);
                form::group(ui, theme, "", |g| {
                    g.row("Item order", "Restore the default order of status bar items.", |ui| {
                        if ui.add(Button::secondary("Reset Layout").size(ButtonSize::Sm)).clicked() {
                            host.set_app_setting("statusBarLeftOrder", Value::Null);
                            host.set_app_setting("statusBarRightOrder", Value::Null);
                        }
                    });
                });
            }
            _ => {}
        }
    }

    /// General › Settings File: open `settings.json` in the editor or show
    /// it in the file manager.
    fn settings_file(&mut self, ui: &mut egui::Ui, theme: &Theme, host: &mut dyn Host, home: &std::path::Path) {
        let path = settings_pages::boo_dir(home).join("settings.json");
        let shown = path.to_string_lossy().into_owned();
        form::group(ui, theme, "Settings File", |g| {
            g.row("Open settings.json", &shown, |ui| {
                reset_button(ui, false);
                if ui.add(Button::secondary("Open").size(ButtonSize::Sm)).clicked() {
                    host.open_in_editor(&shown);
                }
            });
            let label = if cfg!(target_os = "macos") { "Reveal in Finder" } else { "Show in File Manager" };
            g.row(label, "", |ui| {
                reset_button(ui, false);
                if ui.add(Button::secondary("Reveal").size(ButtonSize::Sm)).clicked() {
                    host.reveal(&shown);
                }
            });
        });
    }

    fn search_results(&mut self, ui: &mut egui::Ui, theme: &Theme, host: &mut dyn Host) {
        let query = self.query.trim().to_lowercase();
        let mut any = false;
        let mut jump: Option<Section> = None;
        for hit in model::search(&query) {
            any = true;
            let head = form::Head { title: &hit.title(), link: Some("Go to page"), ..form::Head::default() };
            let shown = form::group_with(ui, theme, head, |g| {
                for field in &hit.fields {
                    self.field(g, host, field);
                }
            });
            if shown.link_clicked {
                jump = Some(hit.section);
            }
        }
        for manifest in self.plugins.clone() {
            let fields: Vec<&SettingField> = manifest
                .settings
                .iter()
                .filter(|f| {
                    manifest.name.to_lowercase().contains(&query)
                        || [f.label, f.help, f.key].iter().any(|s| s.to_lowercase().contains(&query))
                })
                .collect();
            if fields.is_empty() {
                continue;
            }
            any = true;
            let title = format!("{} \u{203A} {}", Section::Plugins.title(), manifest.name);
            let head = form::Head { title: &title, link: Some("Go to page"), ..form::Head::default() };
            let shown = form::group_with(ui, theme, head, |g| {
                for field in fields {
                    self.plugin_field(g, host, manifest.id, field);
                }
            });
            if shown.link_clicked {
                jump = Some(Section::Plugins);
            }
        }
        let mac = cfg!(target_os = "macos");
        let overrides = shortcuts::read_overrides(host);
        let rows = shortcuts::entries(&self.commands, &overrides);
        if rows.iter().any(|e| shortcuts::matches(e, &query, mac)) {
            any = true;
            self.shortcut_list(ui, theme, host, &query);
        }
        if !any {
            form::group(ui, theme, "", |g| g.note("No matching settings"));
        }
        if let Some(section) = jump {
            self.section = Some(section);
            self.query.clear();
        }
    }

    /// One form row for an app or plugin-scoped field: the control, a reset
    /// button while the value differs from the default, and the badges.
    fn field(&mut self, g: &mut form::Group, host: &mut dyn Host, field: &Field) {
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
        };
        g.row_with(row, |ui| {
            if reset_button(ui, modified) {
                new = Some(field.default_value());
                self.editing.remove(&id);
            }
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
                        ui.spacing_mut().slider_width = (width - SLIDER_VALUE).max(60.0);
                        ui.add(egui::Slider::new(&mut v, min..=max).suffix(unit_suffix(field.unit)))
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
                        ui.spacing_mut().slider_width = (width - SLIDER_VALUE).max(60.0);
                        let mut slider =
                            egui::Slider::new(&mut v, min..=max).max_decimals(if max <= 1.0 { 2 } else { 1 });
                        slider = if percent {
                            slider.custom_formatter(format_percent).custom_parser(parse_percent)
                        } else {
                            slider.suffix(unit_suffix(field.unit))
                        };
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
        if let Some(value) = new {
            field.write(host, value);
        }
    }

    /// The installed families, asked of the host the first time a font field shows.
    fn load_fonts(&mut self, host: &mut dyn Host) {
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
    fn font_edit(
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
    fn text_edit(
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

    fn plugin_field(&mut self, g: &mut form::Group, host: &mut dyn Host, plugin: &str, field: &SettingField) {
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
            if reset_button(ui, modified) {
                new = Some(default.clone());
                self.editing.remove(&id);
            }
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
        if let Some(value) = new {
            host.set_plugin_setting(plugin, field.key, value);
        }
    }

    /// The theme cards, a grid per appearance. Following the system, each
    /// grid fills its own slot (both stay clickable, whichever appearance
    /// is on); otherwise a card applies its theme.
    fn theme_cards(&mut self, ui: &mut egui::Ui, theme: &Theme, host: &mut dyn Host) {
        let active_dark = ui.ctx().system_theme().map(|t| t == egui::Theme::Dark);
        for picker in themes::pickers(host) {
            let active = picker.key.is_some() && active_dark == Some(picker.dark);
            theme_cards::heading(ui, theme, picker.title, if active { "Active now" } else { "" });
            let fallback = ThemePreview::fallback(picker.dark);
            let cards: Vec<_> = self
                .themes
                .iter()
                .filter(|t| t.dark == picker.dark)
                .map(|t| theme_cards::Card {
                    name: &t.name,
                    custom: t.custom,
                    preview: self.previews.get(&t.name).unwrap_or(&fallback),
                })
                .collect();
            if let Some(name) = theme_cards::grid(ui, theme, &cards, &picker.selected) {
                picker.pick(host, &name);
            }
        }
    }

    /// The custom themes and their editor; the cards follow a saved change.
    fn custom_themes(&mut self, ui: &mut egui::Ui, theme: &Theme, host: &mut dyn Host) {
        let before = host.app_setting("customThemesV2");
        self.pages.themes.show(ui, theme, host);
        if host.app_setting("customThemesV2") != before {
            self.refresh_themes(host);
        }
    }

    /// The Shortcuts page: every command with its effective shortcut as a
    /// recorder cell, a reset on changed rows, conflicts in red, and "Reset
    /// all" in the heading.
    fn shortcut_list(&self, ui: &mut egui::Ui, theme: &Theme, host: &mut dyn Host, query: &str) {
        let mac = cfg!(target_os = "macos");
        let overrides = shortcuts::read_overrides(host);
        let rows = shortcuts::entries(&self.commands, &overrides);
        let conflicts = shortcuts::conflicts(&rows, mac);
        let mut next = overrides.clone();
        let head = form::Head {
            title: "Command Shortcuts",
            link: (!overrides.is_empty()).then_some("Reset all"),
            ..form::Head::default()
        };
        let shown = form::group_with(ui, theme, head, |g| {
            let mut any = false;
            for entry in rows.iter().filter(|e| shortcuts::matches(e, query, mac)) {
                any = true;
                let key = format!("shortcut.{}", entry.id);
                let line = conflicts
                    .get(&entry.id)
                    .map(|others| shortcuts::conflict_line(others))
                    .or_else(|| shortcuts::problem(&key));
                let row = form::Row {
                    label: &entry.title,
                    modified: entry.modified,
                    problem: line.as_deref(),
                    ..form::Row::default()
                };
                g.row_with(row, |ui| {
                    let text = shortcuts::entry_label(entry, mac);
                    if reset_button(ui, entry.modified) {
                        next.remove(&entry.id);
                    }
                    match shortcuts::record_cell(ui, theme, &key, &text, Rule::Command, mac) {
                        Some(Capture::Chord(spec)) => {
                            shortcuts::apply_override(&mut next, &entry.id, entry.default.as_deref(), Some(&spec), mac)
                        }
                        Some(Capture::Unbind) => {
                            shortcuts::apply_override(&mut next, &entry.id, entry.default.as_deref(), None, mac)
                        }
                        _ => {}
                    }
                });
            }
            if !any {
                g.note("No matching commands");
            }
        });
        if shown.link_clicked {
            next.clear();
        }
        if next != overrides {
            shortcuts::write_overrides(host, &next);
        }
    }

    fn plugin_list(&mut self, ui: &mut egui::Ui, theme: &Theme, host: &mut dyn Host) {
        let plugins = self.plugins.clone();
        form::group(ui, theme, "Installed", |g| {
            if plugins.is_empty() {
                g.note("No plugins");
            }
            for manifest in &plugins {
                let mut enabled = host.is_plugin_enabled(manifest.id);
                let label = if manifest.icon.is_empty() {
                    manifest.name.to_string()
                } else {
                    format!("{}  {}", boo_plugin::icons::icon(manifest.icon), manifest.name)
                };
                let changed =
                    g.row(&label, manifest.description, |ui| form::switch(ui, &mut enabled, &label).changed());
                if changed {
                    host.set_plugin_enabled(manifest.id, enabled);
                }
            }
        });
        let profiles: Vec<String> = self.pages.profiles.profiles().iter().map(|p| p.name.clone()).collect();
        for manifest in plugins {
            let tasks = manifest.id == "agents";
            if manifest.settings.is_empty() && !tasks {
                continue;
            }
            // A disabled plugin keeps its group, greyed: its settings stay
            // readable but do nothing until it is switched on.
            let enabled = host.is_plugin_enabled(manifest.id);
            let open = !self.folded.contains(manifest.id);
            let head = form::Head {
                title: manifest.name,
                subtitle: manifest.description,
                fold: Some(open),
                ..form::Head::default()
            };
            let shown = form::group_with(ui, theme, head, |g| {
                if !enabled {
                    g.ui.disable();
                }
                for field in manifest.settings {
                    self.plugin_field(g, host, manifest.id, field);
                }
                if tasks {
                    task_profile_row(g, host, &profiles);
                }
            });
            if shown.fold_clicked && !self.folded.remove(manifest.id) {
                self.folded.insert(manifest.id.to_string());
            }
        }
    }

    /// The whole window: a backdrop with the title band, a sidebar island
    /// and the page island.
    fn draw(&mut self, ui: &mut egui::Ui, frame: NativeFrame, theme: &Theme, host: &mut dyn Host) {
        form::apply_visuals(ui, theme);
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, theme.backdrop);
        if frame.title_bar > 0.0 {
            let band = Rect::from_min_size(full.min, vec2(full.width(), frame.title_bar));
            let font = form::BODY.font();
            ui.painter().text(band.center(), egui::Align2::CENTER_CENTER, "Settings", font, theme.text);
        }
        let top = full.top() + frame.title_bar.max(0.0) + if frame.title_bar > 0.0 { Space::XXS } else { form::GAP };
        let body = Rect::from_min_max(egui::pos2(full.left() + form::GAP, top), full.max - vec2(form::GAP, form::GAP));
        let side = Rect::from_min_size(body.min, vec2(SIDEBAR_WIDTH, body.height()));
        let page = Rect::from_min_max(egui::pos2(side.right() + form::GAP, body.top()), body.max);

        form::island(ui, side, theme.surface, theme);
        form::in_rect(ui, side.shrink(form::INSET), |ui| self.sidebar(ui, theme));

        form::island(ui, page, theme.surface, theme);
        form::in_rect(ui, page.shrink(1.0), |ui| {
            egui::ScrollArea::vertical().id_salt("boo.windows.settings.page").auto_shrink(false).show(ui, |ui| {
                egui::Frame::new().inner_margin(Space::margin_xy(Space::XXL, Space::XL)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    self.page(ui, theme, host);
                });
            });
        });
    }
}

/// The room a slider leaves for its value box.
const SLIDER_VALUE: f32 = 72.0;
/// The width of a Browse button, with its gap.
const BROWSE_WIDTH: f32 = 76.0;

/// The width of a row's control, from the room its slot has: it grows with
/// the window between 160 and 280 points. The reset button's slot is left
/// out.
fn control_width(ui: &egui::Ui) -> f32 {
    (ui.available_width() - Size::CONTROL_SM - Space::XS).clamp(160.0, 280.0)
}

/// The reset button at the right end of a row. Its slot is always kept so
/// controls stay aligned; the button shows while `modified`. True when
/// clicked.
fn reset_button(ui: &mut egui::Ui, modified: bool) -> bool {
    let side = Size::CONTROL_SM;
    let clicked = if modified {
        let button = Button::icon_only(Icon::RotateCcw).size(ButtonSize::Sm).tooltip("Reset to default");
        settings_pages::named(ui.add(button), "Reset to default").clicked()
    } else {
        ui.allocate_exact_size(vec2(side, side), egui::Sense::hover());
        false
    };
    ui.add_space(Space::XS);
    clicked
}

/// A unit as it follows a number: " pt", or nothing.
fn unit_suffix(unit: &str) -> String {
    if unit.is_empty() || unit == "%" {
        String::new()
    } else {
        format!(" {unit}")
    }
}

/// A fraction shown as a percentage.
fn format_percent(v: f64, _decimals: std::ops::RangeInclusive<usize>) -> String {
    format!("{:.0}%", v * 100.0)
}

fn parse_percent(text: &str) -> Option<f64> {
    text.trim().trim_end_matches('%').trim().parse::<f64>().ok().map(|v| v / 100.0)
}

/// A pop-up button over `options` (value, label, selected), with a native
/// menu; the value picked.
fn choice<'a>(
    ui: &mut egui::Ui,
    id: &str,
    width: f32,
    options: impl Iterator<Item = (Value, &'a str, bool)> + Clone,
) -> Option<Value> {
    let mut current = options.clone().find(|(_, _, selected)| *selected).map_or(Value::Null, |(value, _, _)| value);
    let select = Select::new(id, &mut current).options(options.map(|(value, label, _)| (value, label)));
    ui.add(select.width(width)).changed().then_some(current)
}

/// How many matching families a font field suggests.
const FONT_SUGGESTIONS: usize = 50;

/// The keyboard and dismissal state of one family dropdown.
#[derive(Clone, Default)]
struct FontPick {
    /// The text the state belongs to: typing starts it over.
    query: String,
    /// The highlighted row.
    cursor: usize,
    /// Escape or a pick closed the list for this text.
    dismissed: bool,
}

/// The rows the dropdown shows before it scrolls.
const FONT_ROWS: f32 = 8.0;

/// A floating list of `names` under the text box `field`: full-width rows
/// with the hover fill, scrolling past [`FONT_ROWS`]. Returns the family
/// clicked. `cursor` is the keyboard highlight; `moved` scrolls it into view.
fn font_dropdown(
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

/// The agents plugin's `taskProfile`: the profile new agent tasks start in.
/// "None" clears the setting.
fn task_profile_row(g: &mut form::Group, host: &mut dyn Host, profiles: &[String]) {
    const NONE: &str = "None";
    let stored = host.plugin_setting("agents", "taskProfile").and_then(|v| v.as_str().map(str::to_string));
    let current = stored.unwrap_or_default();
    let options = std::iter::once((Value::from(""), NONE, current.is_empty()))
        .chain(profiles.iter().map(|name| (Value::from(name.as_str()), name.as_str(), *name == current)));
    let picked = g.row("Profile for New Tasks", "Agent tasks start in this profile.", |ui| {
        let width = control_width(ui);
        choice(ui, "plugin.agents.taskProfile", width, options)
    });
    if let Some(value) = picked {
        let value = if value.as_str().is_some_and(str::is_empty) { Value::Null } else { value };
        host.set_plugin_setting("agents", "taskProfile", value);
    }
}

impl Window for SettingsWindow {
    fn id(&self) -> &'static str {
        ID
    }

    fn title(&self) -> &'static str {
        "Settings"
    }

    fn command_title(&self) -> Option<&'static str> {
        Some("Settings\u{2026}")
    }

    fn shortcut(&self) -> Option<&'static str> {
        Some("Primary+Comma")
    }

    fn menu(&self) -> Option<&'static str> {
        Some("Boo")
    }

    fn native(&self) -> Option<NativeWindow> {
        Some(NativeWindow::new(SIZE, MIN_SIZE))
    }

    fn opened(&mut self, cx: &mut PluginContext) {
        if let Some(section) = take_pending() {
            self.section = Some(section);
            self.query.clear();
        }
        self.editing.clear();
        self.refresh(cx.host);
        self.focus = true;
    }

    fn show_native(&mut self, ui: &mut egui::Ui, frame: NativeFrame, _open: &mut bool, cx: &mut PluginContext) {
        // Settings opened again while already open: jump to the section.
        if let Some(section) = take_pending() {
            self.section = Some(section);
            self.query.clear();
        }
        let theme = cx.theme;
        self.draw(ui, frame, theme, cx.host);
    }
}

/// The built-in status bar segments in their default order (left side, then
/// right side, each left to right), with the names the list shows. Live plugin items
/// join them from the host; script segments show up once a saved order
/// mentions them.
const STATUS_SEGMENTS: [(&str, &str, bool); 6] = [
    ("environment", "Connection", true),
    ("path", "Path", true),
    ("process", "Process", true),
    ("ports", "Ports", false),
    ("pane-info", "Pane Info", false),
    ("time", "Clock", false),
];

/// A saved order as a list of ids.
fn saved_order(host: &dyn Host, key: &str) -> Vec<String> {
    host.app_setting(key)
        .and_then(|v| v.as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()))
        .unwrap_or_default()
}

/// The arrangement the bar shows: the saved order merged into the built-in
/// one. Ids only the saved order knows (plugins) stay on their saved side.
fn current_arrangement(host: &dyn Host) -> Arrangement {
    let mut defaults = Arrangement::default();
    for (id, _, left) in STATUS_SEGMENTS {
        if left { &mut defaults.left } else { &mut defaults.right }.push(id.to_string());
    }
    // Live plugin items come in on their default side, before saved-only ids.
    for (key, _, left) in host.status_items() {
        let list = if left { &mut defaults.left } else { &mut defaults.right };
        if !list.contains(&key) {
            list.push(key);
        }
    }
    let (left, right) = (saved_order(host, "statusBarLeftOrder"), saved_order(host, "statusBarRightOrder"));
    for (saved, list) in [(&left, &mut defaults.left), (&right, &mut defaults.right)] {
        for id in saved {
            if !STATUS_SEGMENTS.iter().any(|(known, _, _)| known == id) && !list.contains(id) {
                list.push(id.clone());
            }
        }
    }
    status_layout::arrange(&defaults, &left, &right)
}

/// What the buttons of a segment row ask for.
enum Move {
    Up,
    Down,
    Side,
}

/// Settings › Status Bar › item list: each segment with its side and
/// buttons to move it up, down or to the other side. Both orders are saved
/// together, so a segment moved across stays there.
fn status_bar_layout(ui: &mut egui::Ui, theme: &Theme, host: &mut dyn Host) {
    let arrangement = current_arrangement(host);
    let live = host.status_items();
    let mut change: Option<(String, Move)> = None;
    form::group(ui, theme, "Item order", |g| {
        for (side_name, ids, left) in [("Left", &arrangement.left, true), ("Right", &arrangement.right, false)] {
            for (index, id) in ids.iter().enumerate() {
                let name = STATUS_SEGMENTS
                    .iter()
                    .find(|(known, _, _)| known == id)
                    .map(|(_, n, _)| *n)
                    .or_else(|| live.iter().find(|(key, _, _)| key == id).map(|(_, n, _)| n.as_str()))
                    .unwrap_or(id.as_str());
                let help = format!("{side_name}, position {}", index + 1);
                g.row(name, &help, |ui| {
                    ui.horizontal(|ui| {
                        let up = Button::icon_only(Icon::ArrowUp).size(ButtonSize::Sm).tooltip("Move Up");
                        if ui.add(up.enabled(index > 0)).clicked() {
                            change = Some((id.clone(), Move::Up));
                        }
                        let down = Button::icon_only(Icon::ArrowDown).size(ButtonSize::Sm).tooltip("Move Down");
                        if ui.add(down.enabled(index + 1 < ids.len())).clicked() {
                            change = Some((id.clone(), Move::Down));
                        }
                        let (icon, tip) = if left {
                            (Icon::ArrowRight, "Move to Right Side")
                        } else {
                            (Icon::ArrowLeft, "Move to Left Side")
                        };
                        if ui.add(Button::icon_only(icon).size(ButtonSize::Sm).tooltip(tip)).clicked() {
                            change = Some((id.clone(), Move::Side));
                        }
                    });
                });
            }
        }
    });
    let Some((id, action)) = change else { return };
    let moved = match action {
        Move::Up => status_layout::step(&id, true, &arrangement),
        Move::Down => status_layout::step(&id, false, &arrangement),
        Move::Side => status_layout::move_to_side(&id, !arrangement.left.contains(&id), false, &arrangement),
    };
    host.set_app_setting("statusBarLeftOrder", Value::from(moved.left));
    host.set_app_setting("statusBarRightOrder", Value::from(moved.right));
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::serde_json::json;
    use boo_plugin::{RecordingHost, TerminalContext};

    /// Serializes the tests that touch the shared pending section.
    static PENDING_TESTS: Mutex<()> = Mutex::new(());

    const FIELDS: &[SettingField] = &[
        SettingField::bool("compact", "Compact", false),
        SettingField::number("depth", "Depth", 3.0, 1.0, 10.0),
        SettingField::choice("sort", "Sort", "name", &["name", "size"]),
        SettingField::text("filter", "Filter", "*.rs"),
    ];

    #[test]
    fn plugin_values_fall_back_to_defaults() {
        let mut host = RecordingHost::new();
        assert_eq!(plugin_value(&host, "p", &FIELDS[0]), json!(false));
        assert_eq!(plugin_value(&host, "p", &FIELDS[3]), json!("*.rs"));
        host.set_plugin_setting("p", "depth", json!(50));
        assert_eq!(plugin_value(&host, "p", &FIELDS[1]), json!(10.0), "clamped");
        host.set_plugin_setting("p", "sort", json!("color"));
        assert_eq!(plugin_value(&host, "p", &FIELDS[2]), json!("name"), "unknown option");
        host.set_plugin_setting("p", "sort", json!("size"));
        assert_eq!(plugin_value(&host, "p", &FIELDS[2]), json!("size"));
        host.set_plugin_setting("p", "compact", json!("yes"));
        assert_eq!(plugin_value(&host, "p", &FIELDS[0]), json!(true));
    }

    #[test]
    fn open_at_picks_the_section() {
        let _lock = PENDING_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let mut host = RecordingHost::new();
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut window = SettingsWindow::default();
        open_at(&mut host, Section::Theme);
        assert_eq!(host.calls_to("open_window"), vec!["open_window settings"]);
        window.opened(&mut PluginContext::new("windows", &terminal, &theme, &mut host));
        assert_eq!(window.section(), Section::Theme);
    }

    /// One frame of the window as the native viewport draws it.
    fn draw_pass(ctx: &egui::Context, window: &mut SettingsWindow, open: &mut bool, cx: &mut PluginContext) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(SIZE[0], SIZE[1]))),
            ..Default::default()
        };
        ctx.run_ui(input, |ui| window.show_native(ui, NativeFrame::default(), open, cx)).textures_delta.clear();
    }

    #[test]
    fn opens_natively() {
        let window = SettingsWindow::default();
        let spec = window.native().expect("settings is a native window");
        assert_eq!(spec.size, SIZE);
        assert_eq!(spec.min_size, MIN_SIZE);
    }

    #[test]
    fn every_section_draws() {
        let _lock = PENDING_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let mut host = RecordingHost::new();
        host.manifests = vec![Manifest::new("demo", "Demo", "D").description("A demo").settings(FIELDS)];
        host.commands = vec![Command::new("x", "Thing").menu("View").shortcut("Primary+T")];
        host.app_settings.insert("autoTheme".into(), json!(true));
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let home = std::env::temp_dir().join(format!("boo-settings-draw-{}", std::process::id()));
        let mut window = SettingsWindow { pages: settings_pages::Pages::with_home(&home), ..Default::default() };
        window.opened(&mut PluginContext::new("windows", &terminal, &theme, &mut host));
        let ctx = boo_plugin::style::context();
        for section in Section::ALL {
            window.section = Some(section);
            let mut open = true;
            let mut cx = PluginContext::new("windows", &terminal, &theme, &mut host);
            draw_pass(&ctx, &mut window, &mut open, &mut cx);
            assert!(open, "{section:?}");
        }
        window.query = "font".into();
        let mut open = true;
        let mut cx = PluginContext::new("windows", &terminal, &theme, &mut host);
        draw_pass(&ctx, &mut window, &mut open, &mut cx);
        // Listing the installed fonts only reads.
        let writes = host.calls.iter().filter(|c| c.starts_with("control") && !c.starts_with("control list_fonts"));
        assert_eq!(writes.count(), 0, "drawing changes nothing");
        assert!(host.app_settings.len() == 1);
    }
}
