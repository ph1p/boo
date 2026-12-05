//! The settings window: its own OS window with a sidebar of sections and a
//! page of grouped form rows each, like a macOS preferences window.
//! App settings go through `Host::app_setting`, plugin settings through
//! `Host::plugin_setting`, with the defaults `AppSettings` uses.

use std::collections::HashMap;
use std::sync::Mutex;

use boo_core::status_layout::{self, Arrangement};
use boo_plugin::egui::{self, vec2, Rect};
use boo_plugin::serde_json::Value;
use boo_plugin::style::{Button, ButtonSize, Icon, Select, Space};
use boo_plugin::{
    Command, FieldKind, Host, Manifest, NativeFrame, NativeWindow, PluginContext, SettingField, Theme, ThemePreview,
    Window,
};

use crate::form;
use crate::settings_model::{self as model, Field, Kind, Section};
use crate::settings_pages;
use crate::style;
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

/// The commands with a shortcut, as `(title, shortcut label)`, sorted by
/// menu and title.
pub fn shortcut_rows(commands: &[Command], mac: bool) -> Vec<(String, String)> {
    let mut rows: Vec<(String, String, String)> = commands
        .iter()
        .filter_map(|c| {
            let label = boo_plugin::Shortcut::parse(c.shortcut.as_deref()?)?.label(mac);
            let menu = c.menu.clone().unwrap_or_default();
            let title = if menu.is_empty() { c.title.clone() } else { format!("{menu} \u{25B8} {}", c.title) };
            Some((menu, title, label))
        })
        .collect();
    rows.sort_by(|a, b| (a.0.is_empty(), &a.0, &a.1).cmp(&(b.0.is_empty(), &b.0, &b.1)));
    rows.into_iter().map(|(_, title, label)| (title, label)).collect()
}

/// The sidebar: Swift's section groups, in its order.
const SIDEBAR: &[(&str, &[Section])] = &[
    ("General", &[Section::General, Section::Shortcuts, Section::Notifications, Section::Permissions]),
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
            Section::Shortcuts => self.shortcut_list(ui, theme, ""),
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

    fn search_results(&mut self, ui: &mut egui::Ui, theme: &Theme, host: &mut dyn Host) {
        let query = self.query.trim().to_lowercase();
        let mut any = false;
        for section in Section::ALL {
            let fields: Vec<&Field> = section
                .groups()
                .iter()
                .flat_map(|g| g.fields.iter())
                .filter(|f| model::matches(f, &query) || section.title().to_lowercase().contains(&query))
                .collect();
            if fields.is_empty() {
                continue;
            }
            any = true;
            form::group(ui, theme, section.title(), |g| {
                for field in fields {
                    self.field(g, host, field);
                }
            });
        }
        for manifest in self.plugins.clone() {
            let fields: Vec<&SettingField> = manifest
                .settings
                .iter()
                .filter(|f| [f.label, f.help, f.key].iter().any(|s| s.to_lowercase().contains(&query)))
                .collect();
            if fields.is_empty() {
                continue;
            }
            any = true;
            form::group(ui, theme, manifest.name, |g| {
                for field in fields {
                    self.plugin_field(g, host, manifest.id, field);
                }
            });
        }
        let shortcuts = shortcut_rows(&self.commands, cfg!(target_os = "macos"));
        if shortcuts.iter().any(|(t, l)| t.to_lowercase().contains(&query) || l.to_lowercase().contains(&query)) {
            any = true;
            self.shortcut_list(ui, theme, &query);
        }
        if !any {
            form::group(ui, theme, "", |g| g.note("No matching settings"));
        }
    }

    /// One form row for an app or plugin-scoped field.
    fn field(&mut self, g: &mut form::Group, host: &mut dyn Host, field: &Field) {
        let value = field.read(host);
        let id = format!("{:?}.{}", field.scope, field.key);
        let mut new: Option<Value> = None;
        g.row(field.label, field.help, |ui| match field.kind {
            Kind::Bool(_) => {
                let mut on = value.as_bool().unwrap_or(false);
                if form::switch(ui, &mut on, field.label).changed() {
                    new = Some(Value::Bool(on));
                }
            }
            Kind::IntChoice { options, .. } => {
                let current = value.as_i64().unwrap_or_default();
                new = choice(ui, &id, options.iter().map(|(raw, name)| (Value::from(*raw), *name, *raw == current)));
            }
            Kind::StrChoice { options, .. } => {
                let current = value.as_str().unwrap_or_default();
                new = choice(ui, &id, options.iter().map(|(raw, name)| (Value::from(*raw), *name, *raw == current)));
            }
            Kind::Int { min, max, .. } => {
                let mut v = value.as_i64().unwrap_or_default();
                if settings_pages::named(ui.add(egui::DragValue::new(&mut v).range(min..=max)), field.label).changed() {
                    new = Some(Value::from(v));
                }
            }
            Kind::Size { min, max, .. } => {
                let mut v = value.as_f64().unwrap_or_default();
                let speed = if max <= 1.0 { 0.01 } else { 0.25 };
                let decimals = if max <= 1.0 { 2 } else { 1 };
                let drag = egui::DragValue::new(&mut v).range(min..=max).speed(speed).max_decimals(decimals);
                if settings_pages::named(ui.add(drag), field.label).changed() {
                    new = Some(Value::from(v));
                }
            }
            Kind::Text { placeholder, .. } => {
                let shown = value.as_str().unwrap_or_default().to_string();
                if let Some(text) = self.text_edit(ui, &id, shown, placeholder) {
                    new = Some(Value::from(text));
                }
            }
        });
        if let Some(value) = new {
            field.write(host, value);
        }
    }

    /// A text box over a buffer, so the setting (and its file) is written
    /// once when editing ends, not on every keystroke. Returns the text to
    /// store.
    fn text_edit(&mut self, ui: &mut egui::Ui, id: &str, stored: String, placeholder: &str) -> Option<String> {
        let mut text = self.editing.get(id).cloned().unwrap_or(stored.clone());
        let edit = egui::TextEdit::singleline(&mut text)
            .hint_text(placeholder)
            .desired_width(TEXT_WIDTH)
            .margin(Space::margin_xy(Space::SM, Space::XS));
        let response = ui.add(edit);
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
        let mut new: Option<Value> = None;
        g.row(field.label, field.help, |ui| match &field.kind {
            FieldKind::Bool { .. } => {
                let mut on = value.as_bool().unwrap_or(false);
                if form::switch(ui, &mut on, field.label).changed() {
                    new = Some(Value::Bool(on));
                }
            }
            FieldKind::Text { placeholder, .. } => {
                let shown = value.as_str().unwrap_or_default().to_string();
                if let Some(text) = self.text_edit(ui, &id, shown, placeholder) {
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
                new = choice(ui, &id, options.iter().map(|o| (Value::from(*o), *o, *o == current)));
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

    fn shortcut_list(&self, ui: &mut egui::Ui, theme: &Theme, query: &str) {
        let rows = shortcut_rows(&self.commands, cfg!(target_os = "macos"));
        form::group(ui, theme, "Command Shortcuts", |g| {
            let mut any = false;
            for (title, shortcut) in rows {
                if !query.is_empty()
                    && !title.to_lowercase().contains(query)
                    && !shortcut.to_lowercase().contains(query)
                {
                    continue;
                }
                any = true;
                g.row(&title, "", |ui| style::key_cap(ui, theme, &shortcut));
            }
            if !any {
                g.note("No commands with shortcuts");
            }
        });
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
            if (manifest.settings.is_empty() && !tasks) || !host.is_plugin_enabled(manifest.id) {
                continue;
            }
            form::group(ui, theme, manifest.name, |g| {
                for field in manifest.settings {
                    self.plugin_field(g, host, manifest.id, field);
                }
                if tasks {
                    task_profile_row(g, host, &profiles);
                }
            });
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

/// The width of a text field in a row.
const TEXT_WIDTH: f32 = 220.0;

/// A pop-up button over `options` (value, label, selected), with a native
/// menu; the value picked.
fn choice<'a>(
    ui: &mut egui::Ui,
    id: &str,
    options: impl Iterator<Item = (Value, &'a str, bool)> + Clone,
) -> Option<Value> {
    let mut current = options.clone().find(|(_, _, selected)| *selected).map_or(Value::Null, |(value, _, _)| value);
    let select = Select::new(id, &mut current).options(options.map(|(value, label, _)| (value, label)));
    ui.add(select.width(CHOICE_WIDTH)).changed().then_some(current)
}

/// The width of a pop-up button in a row.
const CHOICE_WIDTH: f32 = 180.0;

/// The agents plugin's `taskProfile`: the profile new agent tasks start in.
/// "None" clears the setting.
fn task_profile_row(g: &mut form::Group, host: &mut dyn Host, profiles: &[String]) {
    const NONE: &str = "None";
    let stored = host.plugin_setting("agents", "taskProfile").and_then(|v| v.as_str().map(str::to_string));
    let current = stored.unwrap_or_default();
    let options = std::iter::once((Value::from(""), NONE, current.is_empty()))
        .chain(profiles.iter().map(|name| (Value::from(name.as_str()), name.as_str(), *name == current)));
    let picked = g.row("Profile for New Tasks", "Agent tasks start in this profile.", |ui| {
        choice(ui, "plugin.agents.taskProfile", options)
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
    fn shortcut_rows_sort_by_menu() {
        let commands = vec![
            Command::new("b", "Zoom").shortcut("Primary+Equals"),
            Command::new("a", "Split Right").menu("Pane").shortcut("Primary+D"),
            Command::new("c", "No Key").menu("Pane"),
            Command::new("d", "Bad").shortcut("Hyper+Q"),
            Command::new("e", "Close").menu("File").shortcut("Primary+W"),
        ];
        let rows = shortcut_rows(&commands, true);
        let titles: Vec<_> = rows.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(titles, vec!["File \u{25B8} Close", "Pane \u{25B8} Split Right", "Zoom"]);
        assert_eq!(rows[1].1, "\u{2318}D");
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
        assert!(host.calls.iter().all(|c| !c.starts_with("control")), "drawing changes nothing");
        assert!(host.app_settings.len() == 1);
    }
}
